// Typed wrappers around the Tauri commands in `src-tauri/src/lib.rs`.
// Money is in øre and quantities are in micro-units, matching the Lean model.

import { invoke } from "@tauri-apps/api/core";

export type Classification = "realisation" | "lager" | "lagerAktie" | "lagerKapital";
export type ClassificationSource = "account" | "override" | "positivliste" | "default";
export type DepotKind = "frit" | "aktiesparekonto" | "ratepension" | "livrente" | "aldersopsparing" | "excluded";

// Spec: ACC-1
export const DEPOT_KIND_LABEL: Record<DepotKind, string> = {
  frit: "Frit depot",
  aktiesparekonto: "Aktiesparekonto",
  ratepension: "Ratepension",
  livrente: "Livrente",
  aldersopsparing: "Aldersopsparing",
  excluded: "Excluded",
};

export interface Account {
  id: string;
  kind: DepotKind;
  label: string;
  depots: string[];
  transactionCount: number;
}

export interface DepotInfo {
  depot: string;
  kind: DepotKind;
  label: string | null;
  transactionCount: number;
}

export interface CostNeed {
  key: string;
  date: string;
  isin: string;
  qty: number;
  rawType: string;
  cost: number | null;
}

export interface SymbolInfo {
  symbol: string;
  exchange: string;
  currency: string;
  name: string;
  manual: boolean;
}

export interface MarketPrice {
  price: number;
  native: number;
  currency: string;
  fx: number;
  date: string;
  symbol: string;
}

export interface PriceUpdate {
  instruments: number;
  prices: number;
  failures: { isin: string; name: string; reason: string }[];
}

export type ReaderProvider = "openRouter" | "anthropic";

export interface ReaderSettings {
  provider: ReaderProvider;
  model: string;
  defaultModel: string;
  modelOverride: string | null;
  openrouterKeySet: boolean;
  anthropicKeySet: boolean;
  /** A key is set for the chosen service. */
  ready: boolean;
}

export const PROVIDER_LABEL: Record<ReaderProvider, string> = { openRouter: "OpenRouter", anthropic: "Anthropic" };

export interface StatementProposal {
  name: string;
  isin: string | null;
  matchedBy: "isin" | "name" | "none";
  ledgerIsin: string | null;
  ledgerName: string | null;
  units: number | null;
  ledgerUnits: number | null;
  unitsDiffer: boolean;
  /** Proposed price per unit, øre. */
  price: number | null;
  basis: string;
  current: number | null;
  currentSource: "manual" | "market" | null;
  problem: string | null;
  selected: boolean;
}

export interface StatementResult {
  fileName: string;
  asOf: string | null;
  year: number | null;
  documentKind: string;
  account: string | null;
  notes: string;
  problem: string | null;
  proposals: StatementProposal[];
}

export interface FxNeed {
  currency: string;
  year: number;
  rows: number;
  unconverted: number;
  referenceRate: number | null;
  ledgerRate: number | null;
  manualRate: number | null;
}
export type TxKind =
  | "buy"
  | "sell"
  | "dividend"
  | "deposit"
  | "withdrawal"
  | "interest"
  | "tax"
  | "corporateAction"
  | "other";

export interface Transaction {
  key: string;
  nordnetId: string;
  depot: string;
  tradeDate: string;
  bookingDate: string;
  kind: TxKind;
  rawType: string;
  name: string;
  isin: string;
  instrumentType: string;
  qty: number;
  qtySigned: number;
  totalQty: number | null;
  purchaseValue: number | null;
  verification: string;
  amount: number;
  currency: string;
  fees: number;
  cancelled: boolean;
  text: string;
}

export interface InstrumentYear {
  year: number;
  qty: number;
  cost: number;
  purchases: number;
  proceeds: number;
  realised: number;
  dividends: number;
  withholding: number;
  valueStart: number | null;
  valueEnd: number | null;
  lager: number | null;
  unrealisedEnd: number | null;
  unrealisedChange: number | null;
  growth: number | null;
  price: number | null;
  priceSource: "manual" | "market" | null;
  /** Where a manual price came from, e.g. a statement. */
  priceNote: string | null;
  market: MarketPrice | null;
  priceNeeded: boolean;
}

export interface InstrumentReport {
  isin: string;
  name: string;
  symbol: SymbolInfo | null;
  classification: Classification;
  classificationSource: ClassificationSource;
  onPositivliste: boolean;
  lastTradePrice: number | null;
  tradeCount: number;
  warnings: string[];
  costNeeded: CostNeed[];
  years: InstrumentYear[];
}

/** A sum over holdings: every known figure added up, and the holdings left out
 * because their figure is unknown (a missing price). Empty `missing` = complete. */
export interface Figure {
  value: number;
  missing: string[];
}

export interface YearSummary {
  year: number;
  isCurrent: boolean;
  growth: Figure;
  realised: number;
  lager: Figure;
  lagerAktie: Figure;
  lagerKapital: Figure;
  unrealisedChange: Figure;
  unrealisedEnd: Figure;
  dividends: number;
  withholding: number;
  valueEnd: Figure;
  missingPrices: string[];
}

export interface Report {
  account: Account;
  currentYear: number;
  years: YearSummary[];
  instruments: InstrumentReport[];
  fxNeeds: FxNeed[];
  warnings: string[];
}

export interface ImportRecord {
  fileName: string;
  importedAtUnix: number;
  rows: number;
  added: number;
  updated: number;
}

export interface PositivlisteSummary {
  sourceFile: string;
  importedAtUnix: number;
  count: number;
}

export interface Status {
  transactionCount: number;
  accounts: Account[];
  depots: DepotInfo[];
  imports: ImportRecord[];
  positivliste: PositivlisteSummary | null;
  marketUpdatedAt: number | null;
  /** The statement reader's settings (the keys themselves never reach the interface). */
  reader: ReaderSettings;
  dataPath: string;
}

export interface IngestResult {
  fileName: string;
  rows: number;
  stats: { added: number; updated: number; unchanged: number };
  warnings: string[];
}

/** Send a file to Rust as a raw binary body (no JSON/base64 round trip). */
async function sendFile<T>(cmd: string, file: File): Promise<T> {
  const bytes = new Uint8Array(await file.arrayBuffer());
  return invoke<T>(cmd, bytes, { headers: { "x-file-name": encodeURIComponent(file.name) } });
}

export const api = {
  status: () => invoke<Status>("get_status"),
  report: (account: string) => invoke<Report>("get_report", { account }),
  transactions: () => invoke<Transaction[]>("list_transactions"),
  ingestTransactions: (file: File) => sendFile<IngestResult>("ingest_transactions", file),
  ingestPositivliste: (file: File) => sendFile<PositivlisteSummary>("ingest_positivliste", file),
  setClassification: (isin: string, classification: Classification | null) =>
    invoke<void>("set_classification", { isin, classification }),
  setPrice: (isin: string, year: number, price: number | null) =>
    invoke<void>("set_price", { isin, year, price }),
  setDepotKind: (depot: string, kind: DepotKind) => invoke<void>("set_depot_kind", { depot, kind }),
  setDepotLabel: (depot: string, label: string | null) => invoke<void>("set_depot_label", { depot, label }),
  /** `rate` in micro-DKK per unit of currency. */
  setFxRate: (currency: string, year: number, rate: number | null) =>
    invoke<void>("set_fx_rate", { currency, year, rate }),
  setTransferCost: (key: string, cost: number | null) => invoke<void>("set_transfer_cost", { key, cost }),
  updateMarketPrices: () => invoke<PriceUpdate>("update_market_prices"),
  /** ECB reference rates for every currency and year the ledger needs. */
  fetchFxRates: () => invoke<{ currencies: string[]; days: number }>("fetch_fx_rates"),
  setSymbol: (isin: string, symbol: string | null) => invoke<void>("set_symbol", { isin, symbol }),
  setApiKey: (provider: ReaderProvider, key: string | null) => invoke<void>("set_api_key", { provider, key }),
  setReader: (provider: ReaderProvider, model: string | null) => invoke<void>("set_reader", { provider, model }),
  /** Sends the file to the chosen service to be read; registers nothing. */
  readStatement: (file: File) => sendFile<StatementResult>("read_statement", file),
  registerStatementPrices: (confirmed: { isin: string; year: number; price: number; note: string }[]) =>
    invoke<number>("register_statement_prices", { confirmed }),
  clearTransactions: () => invoke<void>("clear_transactions"),
};

export function errorMessage(e: unknown): string {
  return typeof e === "string" ? e : e instanceof Error ? e.message : JSON.stringify(e);
}
