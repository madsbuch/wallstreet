import { useEffect, useMemo, useState } from "react";
import { api, errorMessage, type Transaction, type TxKind } from "../api";
import { dkkExact, qty, signClass } from "../format";

const KIND_LABEL: Record<TxKind, string> = {
  buy: "Buy",
  sell: "Sell",
  dividend: "Dividend",
  deposit: "Deposit",
  withdrawal: "Withdrawal",
  interest: "Interest",
  tax: "Tax",
  corporateAction: "Corporate action",
  other: "Other",
};

const PAGE = 200;

// Spec: LDG-1
export function Transactions({ depots, version }: { depots: string[]; version: number }) {
  const [txs, setTxs] = useState<Transaction[]>([]);
  const [query, setQuery] = useState("");
  const [limit, setLimit] = useState(PAGE);
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    api.transactions().then(setTxs, (e) => setError(errorMessage(e)));
  }, [version]);

  const depotKey = depots.join(",");
  const filtered = useMemo(() => {
    const q = query.trim().toLowerCase();
    const inAccount = txs.filter((t) => depots.includes(t.depot));
    if (!q) return inAccount;
    return inAccount.filter((t) =>
      [t.name, t.isin, t.rawType, t.tradeDate, t.text].some((f) => f.toLowerCase().includes(q)),
    );
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [txs, query, depotKey]);

  return (
    <div className="stack">
      <div className="toolbar">
        <input
          className="search"
          type="search"
          placeholder="Search security, ISIN, type, date…"
          value={query}
          onChange={(e) => setQuery(e.target.value)}
        />
        <span className="muted small">{filtered.length} transactions</span>
      </div>
      {error && <div className="callout error">{error}</div>}
      <div className="card flush">
        <div className="table-wrap">
          <table className="num-table tx-table">
            <thead>
              <tr>
                <th>Date</th>
                <th>Type</th>
                <th>Security</th>
                <th>Units</th>
                <th>Amount</th>
                <th>Depot</th>
              </tr>
            </thead>
            <tbody>
              {filtered.slice(0, limit).map((t) => (
                <tr key={t.key} className={t.cancelled ? "cancelled" : ""} title={t.cancelled ? "Cancelled (makuleret)" : undefined}>
                  <td className="mono">{t.tradeDate}</td>
                  <td>
                    <span className={`kind kind-${t.kind}`} title={t.rawType}>
                      {KIND_LABEL[t.kind]}
                    </span>
                  </td>
                  <td className="text">
                    <div>{t.name || t.text || t.rawType}</div>
                    {t.isin && <div className="muted small mono">{t.isin}</div>}
                  </td>
                  <td>{t.qty ? qty(t.qty) : ""}</td>
                  <td className={signClass(t.amount)}>
                    {dkkExact(t.amount)}
                    {t.currency && t.currency !== "DKK" && <span className="tag">{t.currency}</span>}
                  </td>
                  <td className="mono muted">{t.depot}</td>
                </tr>
              ))}
            </tbody>
          </table>
        </div>
      </div>
      {filtered.length > limit && (
        <button className="btn ghost" onClick={() => setLimit((l) => l + PAGE)}>
          Show more
        </button>
      )}
    </div>
  );
}
