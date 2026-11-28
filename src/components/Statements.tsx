import { useRef, useState, type DragEvent } from "react";
import { api, errorMessage, PROVIDER_LABEL, type ReaderSettings, type StatementResult } from "../api";
import { dkkExact, qty } from "../format";
import { Link } from "../router";

type Item =
  | { id: number; fileName: string; state: "reading" }
  | { id: number; fileName: string; state: "error"; error: string }
  | { id: number; fileName: string; state: "read"; result: StatementResult; picked: Set<number>; registered?: number };

const MONTHS = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
const day = (iso: string) => {
  const [y, m, d] = iso.split("-");
  return `${Number(d)} ${MONTHS[Number(m) - 1] ?? m} ${y}`;
};

/** Statements read by a language model: drop files, review proposed year-end prices, register the ones you tick. */
// Spec: STM-1, STM-2, STM-3, STM-5, STM-6, STM-7
export function Statements({
  reader,
  onChanged,
}: {
  reader: ReaderSettings;
  onChanged: () => void;
}) {
  const configured = reader.ready;
  const [items, setItems] = useState<Item[]>([]);
  const [dragging, setDragging] = useState(false);
  const input = useRef<HTMLInputElement>(null);
  const nextId = useRef(1);

  const update = (id: number, f: (i: Item) => Item) => setItems((all) => all.map((i) => (i.id === id ? f(i) : i)));

  const read = async (files: File[]) => {
    for (const file of files) {
      const id = nextId.current++;
      setItems((all) => [{ id, fileName: file.name, state: "reading" }, ...all]);
      try {
        const result = await api.readStatement(file);
        const picked = new Set(result.proposals.flatMap((p, i) => (p.selected ? [i] : [])));
        update(id, () => ({ id, fileName: file.name, state: "read", result, picked }));
      } catch (e) {
        update(id, () => ({ id, fileName: file.name, state: "error", error: errorMessage(e) }));
      }
    }
  };

  const onDrop = (e: DragEvent) => {
    e.preventDefault();
    setDragging(false);
    if (configured && e.dataTransfer.files.length) read(Array.from(e.dataTransfer.files));
  };

  const register = async (item: Extract<Item, { state: "read" }>) => {
    const r = item.result;
    if (r.year == null) return;
    const year = r.year;
    const confirmed = [...item.picked].flatMap((i) => {
      const p = r.proposals[i];
      return p?.ledgerIsin && p.price != null
        ? [{ isin: p.ledgerIsin, year, price: p.price, note: `From ${r.fileName}${r.asOf ? ` (${day(r.asOf)})` : ""}` }]
        : [];
    });
    try {
      const n = await api.registerStatementPrices(confirmed);
      update(item.id, (i) => (i.state === "read" ? { ...i, registered: n } : i));
      onChanged();
    } catch (e) {
      update(item.id, () => ({ id: item.id, fileName: item.fileName, state: "error", error: errorMessage(e) }));
    }
  };

  return (
    <section className="card statements">
      <h2>Statements</h2>
      <p className="muted">
        Drop annual or depot statements, for example Nordnet's årsopgørelse. A language model reads each holding's value
        at the statement's date, the app proposes year-end prices from it, and nothing is registered until you confirm.
      </p>
      <p className="small privacy-note">
        Each file you drop is sent to {PROVIDER_LABEL[reader.provider]} to be read by <span className="mono">{reader.model}</span>,
        with your own API key. Nothing else leaves the device.
      </p>

      {!configured ? (
        <div className="callout small">
          <span>
            Choose how statements are read, and add an API key for {PROVIDER_LABEL[reader.provider]}, on the Settings
            page.
          </span>
          {/* Spec: dial.SEC-9 */}
          <Link className="btn small" to={reader.provider === "openRouter" ? "/settings/analyst" : "/settings/statements"}>
            Open Settings
          </Link>
        </div>
      ) : (
        <div
          className={`dropzone ${dragging ? "dragging" : ""}`}
          onDragOver={(e) => {
            e.preventDefault();
            setDragging(true);
          }}
          onDragLeave={() => setDragging(false)}
          onDrop={onDrop}
        >
          <span>Drop statements here (PDF, PNG, JPEG, WebP or text)</span>
          <button className="btn small" onClick={() => input.current?.click()}>
            Choose files
          </button>
          <input
            ref={input}
            type="file"
            hidden
            multiple
            accept=".pdf,.png,.jpg,.jpeg,.webp,.txt,.csv"
            onChange={(e) => {
              if (e.target.files?.length) read(Array.from(e.target.files));
              e.target.value = "";
            }}
          />
        </div>
      )}

      {items.map((item) => (
        <div key={item.id} className="statement">
          {item.state === "reading" && (
            <div className="muted">
              <span className="mono">{item.fileName}</span> · being read…
            </div>
          )}
          {item.state === "error" && (
            <div className="callout error small">
              <span className="mono">{item.fileName}</span>: {item.error}
            </div>
          )}
          {item.state === "read" && <StatementView item={item} onToggle={(i) => update(item.id, (x) => toggle(x, i))} onRegister={() => register(item)} />}
        </div>
      ))}
    </section>
  );
}

function toggle(item: Item, i: number): Item {
  if (item.state !== "read") return item;
  const picked = new Set(item.picked);
  if (picked.has(i)) picked.delete(i);
  else picked.add(i);
  return { ...item, picked };
}

function StatementView({
  item,
  onToggle,
  onRegister,
}: {
  item: Extract<Item, { state: "read" }>;
  onToggle: (i: number) => void;
  onRegister: () => void;
}) {
  const r = item.result;
  const n = item.picked.size;
  return (
    <>
      <div className="statement-head">
        <div>
          <strong className="mono">{r.fileName}</strong> · {r.documentKind}
          {r.asOf && <> · values at {day(r.asOf)}</>}
          {r.account && <> · account {r.account}</>}
        </div>
        {r.year != null &&
          (item.registered != null ? (
            <span className="pos small">
              Registered {item.registered} price{item.registered === 1 ? "" : "s"} for {r.year}
            </span>
          ) : (
            <button className="btn small" disabled={n === 0} onClick={onRegister}>
              Register {n} price{n === 1 ? "" : "s"} for {r.year}
            </button>
          ))}
      </div>
      {r.problem && <div className="callout warn small">{r.problem}</div>}
      {r.notes && <div className="muted small">The model noted: {r.notes}</div>}
      <div className="table-wrap">
        <table className="num-table statement-table">
          <thead>
            <tr>
              <th />
              <th>Holding</th>
              <th>Units</th>
              <th>Proposed price</th>
              <th>Now</th>
              <th>Check</th>
            </tr>
          </thead>
          <tbody>
            {r.proposals.map((p, i) => {
              const canPick = r.year != null && p.ledgerIsin != null && p.price != null && item.registered == null;
              return (
                <tr key={i} className={p.problem || p.unitsDiffer ? "flagged" : ""}>
                  <td>
                    <input
                      type="checkbox"
                      checked={item.picked.has(i)}
                      disabled={!canPick}
                      onChange={() => onToggle(i)}
                      aria-label={`Register ${p.name}`}
                    />
                  </td>
                  <td className="text">
                    <div>{p.ledgerName ?? p.name}</div>
                    <div className="muted small mono">
                      {p.ledgerIsin ?? p.isin ?? "no ISIN"}
                      {p.matchedBy === "name" && <span className="incomplete"> · matched by name</span>}
                      {p.matchedBy === "none" && <span className="incomplete"> · not in the ledger</span>}
                    </div>
                  </td>
                  <td>
                    {p.units != null ? new Intl.NumberFormat("da-DK", { maximumFractionDigits: 6 }).format(p.units) : "–"}
                    {p.unitsDiffer && p.ledgerUnits != null && (
                      <div className="small incomplete">ledger: {qty(p.ledgerUnits)}</div>
                    )}
                  </td>
                  <td title={p.basis}>{p.price != null ? dkkExact(p.price) : "–"}</td>
                  <td className="muted">
                    {p.current != null ? dkkExact(p.current) : "–"}
                    {p.currentSource && <div className="small">{p.currentSource === "manual" ? "typed" : "market"}</div>}
                  </td>
                  <td className="text small">
                    {p.problem ?? (p.unitsDiffer ? "Units differ from the ledger; the price per unit still holds." : p.basis)}
                  </td>
                </tr>
              );
            })}
          </tbody>
        </table>
      </div>
    </>
  );
}
