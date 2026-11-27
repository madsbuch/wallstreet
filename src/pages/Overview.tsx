import { useEffect, useState } from "react";
import type { Report, YearSummary } from "../api";
import { dkk, dkkSigned, percent, signClass } from "../format";

type Tone = "lager" | "kapital" | "realised" | "deferred" | "dividend";

interface Part {
  key: string;
  label: string;
  hint: string;
  value: number | null;
  tone: Tone;
}

const add = (a: number | null, b: number | null) => (a == null || b == null ? null : a + b);

function SplitBar({ items }: { items: Part[] }) {
  const total = items.reduce((s, p) => s + Math.abs(p.value ?? 0), 0);
  if (total === 0) return <div className="splitbar empty" />;
  return (
    <div className="splitbar" role="img" aria-label="Composition of return">
      {items
        .filter((p) => (p.value ?? 0) !== 0)
        .map((p) => (
          <div
            key={p.key}
            className={`seg tone-${p.tone} ${(p.value ?? 0) < 0 ? "negative" : ""}`}
            style={{ flexGrow: Math.abs(p.value ?? 0) / total }}
            title={`${p.label}: ${dkkSigned(p.value)}`}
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

// Spec: OVR-1, OVR-2, OVR-3, OVR-5, OVR-6
export function Overview({ report, onGoToHoldings }: { report: Report; onGoToHoldings: () => void }) {
  const [year, setYear] = useState<number>(report.currentYear);
  useEffect(() => {
    if (!report.years.some((y) => y.year === year) && report.years.length) setYear(report.years[0].year);
  }, [report, year]);

  const y = report.years.find((s) => s.year === year);
  if (!y) return <div className="card muted">No activity in this account yet.</div>;

  const frit = report.account.kind === "frit";
  const ret = y.growth == null ? null : y.growth + y.dividends;
  const realisationTotal = y.unrealisedChange != null ? y.realised + y.unrealisedChange : null;
  const taxedNow = add(y.lager, y.realised + y.dividends);

  const dividendPart: Part = {
    key: "d",
    label: "Dividends",
    hint: y.withholding ? `Gross. ${dkk(y.withholding)} withheld at source` : "Gross, received this year",
    value: y.dividends,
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
        { key: "r", label: "Realised", hint: "Sold this year, taxed this year", value: y.realised, tone: "realised" },
        { key: "u", label: "Unrealised change", hint: "Taxed when sold", value: y.unrealisedChange, tone: "deferred" },
      ]
    : [];
  const all = [...lagerParts, ...realisationParts, dividendPart];

  // A share is only meaningful when the part pulls in the same direction as the
  // total; with mixed signs (e.g. 167 % / −67 %) it confuses more than it explains.
  // Spec: OVR-4
  const share = (v: number | null) => {
    if (v == null || v === 0 || ret == null || ret === 0) return "";
    const s = v / ret;
    return s >= 0 && s <= 1 ? `${percent(s)} of return` : "";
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
            {s.missingPrices.length > 0 && <span className="dot-warn" aria-label="missing prices" />}
          </button>
        ))}
      </div>

      {y.missingPrices.length > 0 && (
        <div className="callout warn">
          <div>
            <strong>
              {y.missingPrices.length} holding{y.missingPrices.length > 1 ? "s" : ""} need
              {y.missingPrices.length > 1 ? "" : "s"} a price for {y.isCurrent ? "today" : `31 Dec ${y.year}`}:
            </strong>{" "}
            {y.missingPrices
              .map((isin) => report.instruments.find((i) => i.isin === isin)?.name || isin)
              .join(", ")}
            . Until they have one, the year's lager, growth and value are unknown. Realised gains and dividends are
            complete.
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
            <div className={`hero-value ${signClass(ret)}`}>{dkkSigned(ret)}</div>
            <div className="muted small">
              Price growth {dkkSigned(y.growth)} + dividends {dkkSigned(y.dividends)}
            </div>
          </div>
          {frit && (
            <div className="hero-side">
              <div className="eyebrow">Taxed for {y.year}</div>
              <div className="hero-side-value">{dkkSigned(taxedNow)}</div>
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
          />
          {frit && (
            <SplitColumn
              tone="realised"
              title="Realisationsbeskatning"
              subtitle="Taxed when sold (average cost)"
              total={realisationTotal}
              share={share(realisationTotal)}
              parts={realisationParts}
            />
          )}
          <SplitColumn
            tone="dividend"
            title="Udbytte"
            subtitle={dividendPart.hint}
            total={y.dividends}
            share={share(y.dividends)}
            parts={[]}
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
                  <td className={signClass(s.growth)}>{dkkSigned(s.growth == null ? null : s.growth + s.dividends)}</td>
                  {frit ? (
                    <>
                      <td className={signClass(s.lagerAktie)}>{dkkSigned(s.lagerAktie)}</td>
                      <td className={signClass(s.lagerKapital)}>{dkkSigned(s.lagerKapital)}</td>
                      <td className={signClass(s.realised)}>{dkkSigned(s.realised)}</td>
                      <td className={signClass(s.unrealisedChange)}>{dkkSigned(s.unrealisedChange)}</td>
                    </>
                  ) : (
                    <td className={signClass(s.lager)}>{dkkSigned(s.lager)}</td>
                  )}
                  <td className={signClass(s.dividends)}>{dkkSigned(s.dividends)}</td>
                  <td>{dkk(s.valueEnd)}</td>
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

function SplitColumn(props: { tone: Tone; title: string; subtitle: string; total: number | null; share: string; parts: Part[] }) {
  return (
    <div className="split-col">
      <div className="split-head">
        <span className={`swatch tone-${props.tone}`} />
        <div>
          <div className="split-title">{props.title}</div>
          <div className="muted small">{props.subtitle}</div>
        </div>
        <div className="split-total">
          <div className={signClass(props.total)}>{dkkSigned(props.total)}</div>
          <div className="muted small">{props.share}</div>
        </div>
      </div>
      {props.parts.map((p) => (
        <div key={p.key} className="part-row">
          <span className={`swatch small tone-${p.tone}`} />
          <div className="part-label">
            <div>{p.label}</div>
            <div className="muted small">{p.hint}</div>
          </div>
          <div className={`part-value ${signClass(p.value)}`}>{dkkSigned(p.value)}</div>
        </div>
      ))}
    </div>
  );
}
