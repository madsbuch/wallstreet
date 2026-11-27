import { useEffect, useState } from "react";
import {
  api,
  errorMessage,
  DEPOT_KIND_LABEL,
  type Classification,
  type CostNeed,
  type InstrumentReport,
  type InstrumentYear,
  type PriceUpdate,
  type Report,
} from "../api";
import { dkk, dkkExact, dkkSigned, formatDate, oreToInput, parseKroner, qty, signClass } from "../format";

const CLASS_LABEL: Record<Classification, string> = {
  realisation: "Realisation · aktieindkomst",
  lager: "Lager (set by the account type)",
  lagerAktie: "Lager · aktieindkomst",
  lagerKapital: "Lager · kapitalindkomst",
};
const SELECTABLE: Classification[] = ["realisation", "lagerAktie", "lagerKapital"];

// Spec: HLD-1, HLD-6
export function Holdings({
  report,
  marketUpdatedAt,
  onChanged,
}: {
  report: Report;
  marketUpdatedAt: number | null;
  onChanged: () => void;
}) {
  const [showClosed, setShowClosed] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [updating, setUpdating] = useState(false);
  const [update, setUpdate] = useState<PriceUpdate | null>(null);

  const updatePrices = async () => {
    setUpdating(true);
    setError(null);
    try {
      setUpdate(await api.updateMarketPrices());
      onChanged();
    } catch (e) {
      setError(errorMessage(e));
    }
    setUpdating(false);
  };

  const isOpen = (i: InstrumentReport) => {
    const last = i.years[i.years.length - 1];
    return last != null && last.qty !== 0;
  };
  const list = report.instruments
    .filter((i) => showClosed || isOpen(i))
    .sort((a, b) => Number(isOpen(b)) - Number(isOpen(a)) || a.name.localeCompare(b.name));
  const closedCount = report.instruments.filter((i) => !isOpen(i)).length;

  const wrap = (p: Promise<unknown>) =>
    p.then(onChanged).catch((e) => setError(errorMessage(e)));

  return (
    <div className="stack">
      <div className="toolbar">
        <p className="muted">
          Prices per unit in DKK at 31 December (for the current year, the latest price) come from Yahoo Finance.
          Type a price to override it; clear the field to go back to the market price.
        </p>
        <div className="update-prices">
          <button className="btn" onClick={updatePrices} disabled={updating}>
            {updating ? "Updating…" : "Update prices"}
          </button>
          <span className="muted small">
            {marketUpdatedAt ? `Updated ${formatDate(marketUpdatedAt)}` : "Not fetched yet"} · Yahoo Finance
          </span>
        </div>
      </div>
      {update && (
        <div className={`callout ${update.failures.length ? "warn" : ""}`}>
          <div>
            Fetched {update.prices} prices for {update.instruments} securities.
            {update.failures.length > 0 && (
              <ul>
                {update.failures.map((f) => (
                  <li key={f.isin + f.name}>
                    <strong>{f.name || f.isin}</strong>: {f.reason}
                  </li>
                ))}
              </ul>
            )}
          </div>
        </div>
      )}
      <div className="toolbar">
        <span />
        {closedCount > 0 && (
          <label className="toggle">
            <input type="checkbox" checked={showClosed} onChange={(e) => setShowClosed(e.target.checked)} />
            Show {closedCount} closed
          </label>
        )}
      </div>
      {error && <div className="callout error">{error}</div>}
      {list.length === 0 && <div className="card muted">No holdings in the selected depot(s).</div>}
      {list.map((i) => (
        <InstrumentCard
          key={i.isin}
          inst={i}
          currentYear={report.currentYear}
          accountKind={DEPOT_KIND_LABEL[report.account.kind]}
          onClassify={(c) => wrap(api.setClassification(i.isin, c))}
          onPrice={(y, p) => wrap(api.setPrice(i.isin, y, p))}
          onSymbol={(s) => wrap(api.setSymbol(i.isin, s))}
          onCost={(key, c) => wrap(api.setTransferCost(key, c))}
        />
      ))}
    </div>
  );
}

// Spec: HLD-2, HLD-5, MOD-3
function InstrumentCard({
  inst,
  currentYear,
  accountKind,
  onClassify,
  onPrice,
  onCost,
  onSymbol,
}: {
  inst: InstrumentReport;
  currentYear: number;
  accountKind: string;
  onClassify: (c: Classification | null) => void;
  onPrice: (year: number, price: number | null) => void;
  onCost: (key: string, cost: number | null) => void;
  onSymbol: (symbol: string | null) => void;
}) {
  const lager = inst.classification !== "realisation";
  const fixedByAccount = inst.classificationSource === "account";
  const hasDividends = inst.years.some((y) => y.dividends !== 0);
  const autoLabel = inst.onPositivliste ? CLASS_LABEL.lagerAktie : CLASS_LABEL.realisation;
  return (
    <section className="card instrument">
      <header className="instrument-head">
        <div className="instrument-title">
          <h3>{inst.name || inst.isin}</h3>
          <div className="muted small mono">
            {inst.isin} · {inst.tradeCount} trade{inst.tradeCount === 1 ? "" : "s"}
            {inst.lastTradePrice != null && <> · last trade {dkkExact(inst.lastTradePrice)}/unit incl. fees</>}
          </div>
          <SymbolEditor symbol={inst.symbol} onCommit={onSymbol} />
        </div>
        <div className="instrument-badges">
          {inst.onPositivliste && <span className="badge lager">Positivliste</span>}
          <span className={`badge ${lager ? (inst.classification === "lagerKapital" ? "kapital" : "lager") : "realised"}`}>
            {lager ? "Lager" : "Realisation"}
          </span>
        </div>
      </header>

      {fixedByAccount ? (
        <p className="muted small">Lagerbeskattet as part of the {accountKind.toLowerCase()}, whatever the instrument.</p>
      ) : (
        <label className="field">
          <span>Tax treatment</span>
          <select
            value={inst.classificationSource === "override" ? inst.classification : ""}
            onChange={(e) => onClassify(e.target.value === "" ? null : (e.target.value as Classification))}
          >
            <option value="">Automatic: {autoLabel}</option>
            {SELECTABLE.map((c) => (
              <option key={c} value={c}>
                {CLASS_LABEL[c]}
              </option>
            ))}
          </select>
        </label>
      )}

      {inst.costNeeded.map((c) => (
        <CostRow key={c.key} need={c} onCommit={(v) => onCost(c.key, v)} />
      ))}

      {inst.warnings.map((w) => (
        <div key={w} className="callout warn small">
          {w}
        </div>
      ))}

      <div className="table-wrap">
        <table className="num-table">
          <thead>
            <tr>
              <th>Year</th>
              <th>Units</th>
              <th>Cost basis</th>
              <th>Price / unit</th>
              <th>Value</th>
              <th>{lager ? "Lager gain" : "Realised"}</th>
              {!lager && <th>Unrealised</th>}
              {hasDividends && <th>Dividends</th>}
            </tr>
          </thead>
          <tbody>
            {[...inst.years].reverse().map((y) => (
              <tr key={y.year}>
                <td>{y.year === currentYear ? `${y.year} (now)` : y.year}</td>
                <td>{qty(y.qty)}</td>
                <td>{dkk(y.cost)}</td>
                <td>
                  {y.priceNeeded || y.price != null ? (
                    <PriceInput
                      value={y.price}
                      auto={y.priceSource === "market"}
                      title={marketTitle(y)}
                      missing={y.priceNeeded && y.price == null}
                      onCommit={(p) => onPrice(y.year, p)}
                    />
                  ) : (
                    <span className="muted">–</span>
                  )}
                </td>
                <td>{dkk(y.valueEnd)}</td>
                {lager ? (
                  <td className={signClass(y.lager)}>{dkkSigned(y.lager)}</td>
                ) : (
                  <td className={signClass(y.realised)}>{dkkSigned(y.realised)}</td>
                )}
                {!lager && <td className={signClass(y.unrealisedEnd)}>{dkkSigned(y.unrealisedEnd)}</td>}
                {hasDividends && (
                  <td className={signClass(y.dividends)} title={y.withholding ? `${dkk(y.withholding)} withheld` : undefined}>
                    {dkkSigned(y.dividends)}
                  </td>
                )}
              </tr>
            ))}
          </tbody>
        </table>
      </div>
    </section>
  );
}

// Spec: PRC-10
function marketTitle(y: InstrumentYear): string | undefined {
  const m = y.market;
  if (!m) return undefined;
  const native = new Intl.NumberFormat("da-DK", { maximumFractionDigits: 4 }).format(m.native);
  const fx = m.currency === "DKK" ? "" : ` × ${new Intl.NumberFormat("da-DK", { maximumFractionDigits: 4 }).format(m.fx)} DKK/${m.currency}`;
  const prefix = y.priceSource === "manual" ? "Overridden. Market: " : "";
  return `${prefix}${m.symbol} close ${m.date}: ${native} ${m.currency}${fx}`;
}

// Spec: PRC-4
function SymbolEditor({ symbol, onCommit }: { symbol: InstrumentReport["symbol"]; onCommit: (s: string | null) => void }) {
  const [editing, setEditing] = useState(false);
  const [text, setText] = useState(symbol?.symbol ?? "");
  useEffect(() => setText(symbol?.symbol ?? ""), [symbol?.symbol]);
  if (editing) {
    return (
      <div className="symbol-edit">
        <input
          autoFocus
          className="symbol-input mono"
          value={text}
          placeholder="Yahoo symbol, e.g. EUNL.DE"
          onChange={(e) => setText(e.target.value)}
          onKeyDown={(e) => {
            if (e.key === "Enter") {
              setEditing(false);
              onCommit(text.trim() || null);
            } else if (e.key === "Escape") setEditing(false);
          }}
          onBlur={() => setEditing(false)}
          aria-label="Yahoo Finance symbol"
        />
        <span className="muted small">Enter to save; empty to search by ISIN again</span>
      </div>
    );
  }
  return (
    <button className="symbol-chip" onClick={() => setEditing(true)} title="Change the Yahoo Finance symbol">
      {symbol ? (
        <>
          <span className="mono">{symbol.symbol}</span>
          {symbol.exchange && <span>· {symbol.exchange}</span>}
          {symbol.currency && <span>· {symbol.currency}</span>}
          {symbol.manual && <span>· set by you</span>}
        </>
      ) : (
        <span>No market symbol yet. Update prices or set one</span>
      )}
    </button>
  );
}

// Spec: HLD-4, CA-7
function CostRow({ need, onCommit }: { need: CostNeed; onCommit: (ore: number | null) => void }) {
  return (
    <div className={`callout small ${need.cost == null ? "warn" : ""}`}>
      <div>
        <strong>{qty(need.qty)} units received {need.date}</strong>{" "}
        <span className="muted">({need.rawType})</span>. The ledger has no acquisition cost for them. Enter the total
        cost in DKK, e.g. from the broker they came from.
      </div>
      <PriceInput value={need.cost} missing={need.cost == null} onCommit={onCommit} label="Total acquisition cost in DKK" />
    </div>
  );
}

// Spec: HLD-3, PRC-9
function PriceInput({
  value,
  missing,
  onCommit,
  label = "Price per unit in DKK",
  auto = false,
  title,
}: {
  value: number | null;
  missing: boolean;
  onCommit: (ore: number | null) => void;
  label?: string;
  /** The value comes from market data, not the user. */
  auto?: boolean;
  title?: string;
}) {
  const [text, setText] = useState(oreToInput(value));
  const [invalid, setInvalid] = useState(false);
  useEffect(() => setText(oreToInput(value)), [value]);

  const commit = () => {
    const parsed = parseKroner(text);
    if (text.trim() !== "" && parsed == null) {
      setInvalid(true);
      return;
    }
    setInvalid(false);
    if (parsed !== value) onCommit(parsed);
  };

  return (
    <input
      className={`price-input ${auto ? "auto" : ""} ${missing ? "missing" : ""} ${invalid ? "invalid" : ""}`}
      title={title}
      inputMode="decimal"
      placeholder={missing ? "Needed" : ""}
      value={text}
      onChange={(e) => setText(e.target.value)}
      onBlur={commit}
      onKeyDown={(e) => e.key === "Enter" && (e.target as HTMLInputElement).blur()}
      aria-label={label}
    />
  );
}
