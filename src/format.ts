const kr0 = new Intl.NumberFormat("da-DK", { style: "currency", currency: "DKK", maximumFractionDigits: 0 });
const kr2 = new Intl.NumberFormat("da-DK", { style: "currency", currency: "DKK", minimumFractionDigits: 2 });
const num = new Intl.NumberFormat("da-DK", { maximumFractionDigits: 6 });
const dec2 = new Intl.NumberFormat("da-DK", { minimumFractionDigits: 2, maximumFractionDigits: 2 });
const pct = new Intl.NumberFormat("da-DK", { style: "percent", maximumFractionDigits: 0 });

/** Format øre as whole kroner. */
export const dkk = (ore: number | null | undefined) => (ore == null ? "–" : kr0.format(ore / 100));
/** Format øre with øre precision. */
export const dkkExact = (ore: number | null | undefined) => (ore == null ? "–" : kr2.format(ore / 100));
/** Signed, for gains. */
export const dkkSigned = (ore: number | null | undefined) =>
  ore == null ? "–" : (ore > 0 ? "+" : "") + kr0.format(ore / 100);
/** Micro-units → units. */
export const qty = (micro: number) => num.format(micro / 1_000_000);
/** øre → "1.234,56" for editing. */
export const oreToInput = (ore: number | null) => (ore == null ? "" : dec2.format(ore / 100));
export const percent = (x: number) => pct.format(x);

/** Parse "1.234,56", "1234,56" or "1234.56" into a number (no rounding). */
function parseDecimal(input: string): number | null {
  let s = input.replace(/[\s kr.]*$/i, "").replace(/[\s ]/g, "");
  if (s === "") return null;
  if (s.includes(",")) s = s.replace(/\./g, "").replace(",", ".");
  const v = Number(s);
  return Number.isFinite(v) ? v : null;
}

/** Parse kroner into øre. */
export function parseKroner(input: string): number | null {
  const v = parseDecimal(input);
  return v == null ? null : Math.round(v * 100);
}

/** micro-DKK per unit → "6,8950" for editing. */
export const rateToInput = (micro: number | null) =>
  micro == null ? "" : new Intl.NumberFormat("da-DK", { minimumFractionDigits: 4, maximumFractionDigits: 6 }).format(micro / 1_000_000);

/** Parse a DKK-per-unit exchange rate into micro-DKK. */
export function parseRate(input: string): number | null {
  const v = parseDecimal(input);
  return v == null ? null : Math.round(v * 1_000_000);
}

export const signClass = (v: number | null | undefined) => (v == null || v === 0 ? "" : v > 0 ? "pos" : "neg");

export const formatDate = (unix: number) =>
  new Date(unix * 1000).toLocaleString("da-DK", { dateStyle: "medium", timeStyle: "short" });
