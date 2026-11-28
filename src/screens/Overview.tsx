import { useEffect, useState } from "react";
import type { Figure, Report, YearSummary } from "../api";
import { dkk, dkkSigned, percent, signClass } from "../format";

type Tone = "lager" | "kapital" | "realised" | "deferred" | "dividend";

interface Part {
  key: string;
  label: string;
  hint: string;
  value: Figure;
  tone: Tone;
}

/** A complete figure. */
const known = (value: number): Figure => ({ value, missing: [] });

/** Sum of figures: the known amounts add up, and what any of them leaves out is left out of the sum. */
// Spec: RET-6
function plus(...figs: Figure[]): Figure {
  return {
    value: figs.reduce((s, f) => s + f.value, 0),
    missing: [...new Set(figs.flatMap((f) => f.missing))],
  };
}

/** An amount, marked when it leaves holdings out: `+ ?`, warning colour, and their names. */
// Spec: OVR-7
function Amount({ f, names, plain = false }: { f: Figure; names: (isins: string[]) => string; plain?: boolean }) {
  const incomplete = f.missing.length > 0;
  const text = plain ? dkk(f.value) : dkkSigned(f.value);
  return (
    <span
      className={`${signClass(f.value)} ${incomplete ? "incomplete" : ""}`}
      title={incomplete ? `Leaves out ${names(f.missing)}: no price` : undefined}
    >
      {text}
      {incomplete && <span className="unknown-mark"> + ?</span>}
    </span>
  );
}

function SplitBar({ items }: { items: Part[] }) {
  const total = items.reduce((s, p) => s + Math.abs(p.value.value), 0);
  if (total === 0) return <div className="splitbar empty" />;
  return (
    <div className="splitbar" role="img" aria-label="Composition of return">
      {items
        .filter((p) => p.value.value !== 0)
        .map((p) => (
          <div
            key={p.key}
            className={`seg tone-${p.tone} ${p.value.value < 0 ? "negative" : ""}`}
            style={{ flexGrow: Math.abs(p.value.value) / total }}
            title={`${p.label}: ${dkkSigned(p.value.value)}${p.value.missing.length ? " + ?" : ""}`}
          />
        ))}
    </div>
  );
}

function lagerHint(kind: Report["account"]["kind"]) {
  switch (kind) {
    case "aktiesparekonto":
      return "Aktiesparekonto: everything is taxed yearly on market value";
    case "ratepension":
    case "livrente":
    case "aldersopsparing":
      return "Pension (PAL): everything is taxed yearly on market value";
    default:
      return "Taxed every year on market value";
  }
}

// Spec: OVR-1, OVR-2, OVR-3, OVR-5, OVR-6, OVR-7
export function Overview({ report, onGoToHoldings }: { report: Report; onGoToHoldings: () => void }) {
  const [year, setYear] = useState<number>(report.currentYear);
  useEffect(() => {
    if (!report.years.some((y) => y.year === year) && report.years.length) setYear(report.years[0].year);
  }, [report, year]);

  const y = report.years.find((s) => s.year === year);
  if (!y) return <div className="card muted">No activity in this account yet.</div>;

  const nameOf = (isin: string) => report.instruments.find((i) => i.isin === isin)?.name || isin;
  const names = (isins: string[]) => isins.map(nameOf).join(", ");

  const frit = report.account.kind === "frit";
  const dividends = known(y.dividends);
  const ret = plus(y.growth, dividends);
  const realisationTotal = plus(known(y.realised), y.unrealisedChange);
  const taxedNow = plus(y.lager, known(y.realised), dividends);
  // Every holding the year leaves out: no price at its end, or at its start.
  const gaps = [...new Set([...y.missingPrices, ...ret.missing, ...y.valueEnd.missing])];

  const dividendPart: Part = {
    key: "d",
    label: "Dividends",
    hint: y.withholding ? `Gross. ${dkk(y.withholding)} withheld at source` : "Gross, received this year",
    value: dividends,
    tone: "dividend",
  };
  const lagerParts: Part[] = frit
    ? [
        { key: "la", label: "Lager · aktieindkomst", hint: "Positivliste funds", value: y.lagerAktie, tone: "lager" },
        { key: "lk", label: "Lager · kapitalindkomst", hint: "Other investment companies", value: y.lagerKapital, tone: "kapital" },
      ]
    : [{ key: "l", label: "Lager", hint: lagerHint(report.account.kind), value: y.lager, tone: "lager" }];
  const realisationParts: Part[] = frit
    ? [
        { key: "r", label: "Realised", hint: "Sold this year, taxed this year", value: known(y.realised), tone: "realised" },
        { key: "u", label: "Unrealised change", hint: "Taxed when sold", value: y.unrealisedChange, tone: "deferred" },
      ]
    : [];
  const all = [...lagerParts, ...realisationParts, dividendPart];

  // A share is only meaningful when the part pulls in the same direction as the
  // total; with mixed signs (e.g. 167 % / −67 %) it confuses more than it explains.
  // Computed from known amounts, it says so when either side leaves holdings out.
  // Spec: OVR-4, OVR-7
  const share = (v: Figure) => {
    if (v.value === 0 || ret.value === 0) return "";
    const s = v.value / ret.value;
    if (s < 0 || s > 1) return "";
    return `${percent(s)} of return${v.missing.length || ret.missing.length ? " (incomplete)" : ""}`;
  };

  return (
    <div className="stack">
      <div className="year-pills" role="tablist" aria-label="Year">
        {report.years.map((s) => (
          <button
            key={s.year}
            role="tab"
            aria-selected={s.year === year}
            className={s.year === year ? "pill active" : "pill"}
            onClick={() => setYear(s.year)}
          >
            {s.year}
            {(s.missingPrices.length > 0 || s.growth.missing.length > 0 || s.valueEnd.missing.length > 0) && (
              <span className="dot-warn" aria-label="incomplete: missing prices" />
            )}
          </button>
        ))}
      </div>

      {gaps.length > 0 && (
        <div className="callout warn">
          <div>
            <strong>
              Incomplete: {gaps.length} holding{gaps.length > 1 ? "s" : ""} without a price this year:
            </strong>{" "}
            {names(gaps)}. Every figure marked <span className="incomplete">+ ?</span> adds up all other holdings and
            leaves these out. Realised gains and dividends are complete.
          </div>
          <button className="btn small" onClick={onGoToHoldings}>
            Enter prices
          </button>
        </div>
      )}

      <section className="card hero">
        <div className="hero-head">
          <div>
            <div className="eyebrow">{y.isCurrent ? `Return so far in ${y.year}` : `Return in ${y.year}`}</div>
            <div className="hero-value">
              <Amount f={ret} names={names} />
            </div>
            <div className="muted small">
              Price growth <Amount f={y.growth} names={names} /> + dividends {dkkSigned(y.dividends)}
            </div>
          </div>
          {frit && (
            <div className="hero-side">
              <div className="eyebrow">Taxed for {y.year}</div>
              <div className="hero-side-value">
                <Amount f={taxedNow} names={names} />
              </div>
              <div className="muted small">Lager + realised + dividends</div>
            </div>
          )}
        </div>
        <SplitBar items={all} />
        <div className={`split-grid ${frit ? "three" : ""}`}>
          <SplitColumn
            tone="lager"
            title="Lagerbeskatning"
            subtitle={frit ? "Taxed every year on market value" : lagerHint(report.account.kind)}
            total={y.lager}
            share={share(y.lager)}
            parts={frit ? lagerParts : []}
            names={names}
          />
          {frit && (
            <SplitColumn
              tone="realised"
              title="Realisationsbeskatning"
              subtitle="Taxed when sold (average cost)"
              total={realisationTotal}
              share={share(realisationTotal)}
              parts={realisationParts}
              names={names}
            />
          )}
          <SplitColumn
            tone="dividend"
            title="Udbytte"
            subtitle={dividendPart.hint}
            total={dividends}
            share={share(dividends)}
            parts={[]}
            names={names}
          />
        </div>
      </section>

      <section className="card">
        <h2>All years</h2>
        <div className="table-wrap">
          <table className="num-table">
            <thead>
              <tr>
                <th>Year</th>
                <th>Return</th>
                {frit ? (
                  <>
                    <th>Lager · aktie</th>
                    <th>Lager · kapital</th>
                    <th>Realised</th>
                    <th>Unrealised Δ</th>
                  </>
                ) : (
                  <th>Lager</th>
                )}
                <th>Dividends</th>
                <th>Value end</th>
              </tr>
            </thead>
            <tbody>
              {report.years.map((s: YearSummary) => (
                <tr key={s.year} className={s.year === year ? "selected" : ""} onClick={() => setYear(s.year)}>
                  <td>
                    {s.year}
                    {s.isCurrent && <span className="tag">YTD</span>}
                  </td>
                  <td>
                    <Amount f={plus(s.growth, known(s.dividends))} names={names} />
                  </td>
                  {frit ? (
                    <>
                      <td>
                        <Amount f={s.lagerAktie} names={names} />
                      </td>
                      <td>
                        <Amount f={s.lagerKapital} names={names} />
                      </td>
                      <td className={signClass(s.realised)}>{dkkSigned(s.realised)}</td>
                      <td>
                        <Amount f={s.unrealisedChange} names={names} />
                      </td>
                    </>
                  ) : (
                    <td>
                      <Amount f={s.lager} names={names} />
                    </td>
                  )}
                  <td className={signClass(s.dividends)}>{dkkSigned(s.dividends)}</td>
                  <td>
                    <Amount f={s.valueEnd} names={names} plain />
                  </td>
                </tr>
              ))}
            </tbody>
          </table>
        </div>
      </section>

      {report.warnings.length > 0 && (
        <div className="callout">
          <ul>
            {report.warnings.map((w) => (
              <li key={w}>{w}</li>
            ))}
          </ul>
        </div>
      )}

      <p className="muted small disclaimer">
        Shows which tax regime each krone of return falls under; it does not compute tax. Everything is derived from
        your Nordnet ledger plus the prices you enter. The maths is ported from a formally verified Lean model (see{" "}
        <code>lean/</code>).
      </p>
    </div>
  );
}

function SplitColumn(props: {
  tone: Tone;
  title: string;
  subtitle: string;
  total: Figure;
  share: string;
  parts: Part[];
  names: (isins: string[]) => string;
}) {
  return (
    <div className="split-col">
      <div className="split-head">
        <span className={`swatch tone-${props.tone}`} />
        <div>
          <div className="split-title">{props.title}</div>
          <div className="muted small">{props.subtitle}</div>
        </div>
        <div className="split-total">
          <Amount f={props.total} names={props.names} />
          <div className="muted small">{props.share}</div>
        </div>
      </div>
      {props.parts.map((p) => (
        <div key={p.key} className="part-row">
          <span className={`swatch small tone-${p.tone}`} />
          <div className="part-label">
            <div>{p.label}</div>
            <div className="muted small">
              {p.hint}
              {p.value.missing.length > 0 && (
                <span className="incomplete"> · leaves out {props.names(p.value.missing)}</span>
              )}
            </div>
          </div>
          <div className="part-value">
            <Amount f={p.value} names={props.names} />
          </div>
        </div>
      ))}
    </div>
  );
}
