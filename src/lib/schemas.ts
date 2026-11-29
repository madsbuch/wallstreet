/**
 * The single home for parsing untrusted data: the results of Tauri commands and
 * any JSON text. Every boundary has a zod schema here and the types the interface
 * uses are inferred from them, so nothing is cast and no shape is taken on trust.
 * ESLint bans `JSON.parse` and `invoke<T>` everywhere else (eslint.config.js).
 */
import { z } from "zod";

// Spec: keel.JSN-1, keel.JSN-2

/** The one sanctioned `JSON.parse`: always feed the result to a schema. */
export function parseJson(text: string): unknown {
  const value: unknown = JSON.parse(text);
  return value;
}

// ---------------------------------------------------------------------------
// Enums
// ---------------------------------------------------------------------------

export const ClassificationSchema = z.enum(["realisation", "lager", "lagerAktie", "lagerKapital"]);
export type Classification = z.infer<typeof ClassificationSchema>;
export const ClassificationSourceSchema = z.enum(["account", "override", "positivliste", "default"]);
export const DepotKindSchema = z.enum(["frit", "aktiesparekonto", "ratepension", "livrente", "aldersopsparing", "excluded"]);
export type DepotKind = z.infer<typeof DepotKindSchema>;
export const ReaderProviderSchema = z.enum(["openRouter", "anthropic"]);
export type ReaderProvider = z.infer<typeof ReaderProviderSchema>;
export const TxKindSchema = z.enum([
  "buy",
  "sell",
  "dividend",
  "deposit",
  "withdrawal",
  "interest",
  "tax",
  "corporateAction",
  "other",
]);
export type TxKind = z.infer<typeof TxKindSchema>;
const PriceSourceSchema = z.enum(["manual", "market"]);

// ---------------------------------------------------------------------------
// Command results
// ---------------------------------------------------------------------------

const AccountSchema = z.object({
  id: z.string(),
  kind: DepotKindSchema,
  label: z.string(),
  depots: z.array(z.string()),
  transactionCount: z.number(),
});
export type Account = z.infer<typeof AccountSchema>;

const DepotInfoSchema = z.object({
  depot: z.string(),
  kind: DepotKindSchema,
  label: z.string().nullable(),
  transactionCount: z.number(),
});
export type DepotInfo = z.infer<typeof DepotInfoSchema>;

const CostNeedSchema = z.object({
  key: z.string(),
  date: z.string(),
  isin: z.string(),
  qty: z.number(),
  rawType: z.string(),
  cost: z.number().nullable(),
});
export type CostNeed = z.infer<typeof CostNeedSchema>;

const SymbolInfoSchema = z.object({
  symbol: z.string(),
  exchange: z.string(),
  currency: z.string(),
  name: z.string(),
  manual: z.boolean(),
});

const MarketPriceSchema = z.object({
  price: z.number(),
  native: z.number(),
  currency: z.string(),
  fx: z.number(),
  date: z.string(),
  symbol: z.string(),
});

const PriceUpdateSchema = z.object({
  instruments: z.number(),
  prices: z.number(),
  failures: z.array(z.object({ isin: z.string(), name: z.string(), reason: z.string() })),
});
export type PriceUpdate = z.infer<typeof PriceUpdateSchema>;

const ReaderSettingsSchema = z.object({
  provider: ReaderProviderSchema,
  model: z.string(),
  defaultModel: z.string(),
  modelOverride: z.string().nullable(),
  openrouterKeySet: z.boolean(),
  anthropicKeySet: z.boolean(),
  /** A saved key's last four characters: all the interface ever sees of it (STM-3). */
  openrouterKeyTail: z.string().nullable(),
  anthropicKeyTail: z.string().nullable(),
  ready: z.boolean(),
});
export type ReaderSettings = z.infer<typeof ReaderSettingsSchema>;

/** The analyst's settings; its key is the app's one OpenRouter key. */
const AnalystSettingsSchema = z.object({
  model: z.string().nullable(),
  keyTail: z.string().nullable(),
  /** OpenRouter no longer offers the chosen model. */
  modelMissing: z.boolean(),
  /** What still has to be set before the analyst can answer. */
  missing: z.enum(["key", "model"]).nullable(),
});
export type AnalystSettings = z.infer<typeof AnalystSettingsSchema>;

const KeyCheckSchema = z.object({
  accepted: z.boolean(),
  reason: z.string().nullable(),
  creditRemaining: z.number().nullable(),
});
export type KeyCheck = z.infer<typeof KeyCheckSchema>;

const ModelInfoSchema = z.object({
  id: z.string(),
  name: z.string(),
  provider: z.string(),
  contextLength: z.number().nullable(),
  promptPerMillion: z.number().nullable(),
  completionPerMillion: z.number().nullable(),
});
export type ModelInfo = z.infer<typeof ModelInfoSchema>;

const ChatItemSchema = z.discriminatedUnion("kind", [
  z.object({ kind: z.literal("user"), text: z.string() }),
  z.object({ kind: z.literal("assistant"), text: z.string(), model: z.string(), stopped: z.boolean() }),
  z.object({
    kind: z.literal("query"),
    sql: z.string(),
    rowCount: z.number(),
    columns: z.array(z.string()),
    rows: z.array(z.array(z.unknown())),
    truncated: z.boolean(),
    error: z.string().nullable(),
  }),
  z.object({
    kind: z.literal("change"),
    id: z.string(),
    summary: z.string(),
    path: z.string().nullable(),
    state: z.enum(["done", "undone"]),
  }),
  z.object({
    kind: z.literal("proposal"),
    id: z.string(),
    summary: z.string(),
    lost: z.string(),
    state: z.enum(["proposed", "confirmed", "declined"]),
  }),
  z.object({ kind: z.literal("open"), path: z.string() }),
  z.object({
    kind: z.literal("error"),
    errorKind: z.enum(["key", "credit", "rateLimit", "model", "network", "tooLong", "other"]),
    message: z.string(),
  }),
]);
export type ChatItem = z.infer<typeof ChatItemSchema>;

const ChatSummarySchema = z.object({ id: z.string(), title: z.string().nullable(), updatedAt: z.number() });
export type ChatSummary = z.infer<typeof ChatSummarySchema>;
const ChatSchema = z.object({ id: z.string(), title: z.string().nullable(), items: z.array(ChatItemSchema) });
export type Chat = z.infer<typeof ChatSchema>;

const AnalystEventSchema = z.discriminatedUnion("kind", [
  z.object({ kind: z.literal("chat"), id: z.string() }),
  z.object({ kind: z.literal("text"), delta: z.string() }),
  z.object({ kind: z.literal("item"), item: ChatItemSchema }),
  z.object({ kind: z.literal("changed") }),
  z.object({ kind: z.literal("title"), title: z.string() }),
  z.object({ kind: z.literal("done") }),
]);
export type AnalystEvent = z.infer<typeof AnalystEventSchema>;

const UndoResultSchema = z.object({ undone: z.boolean(), reason: z.string().nullable() });
export type UndoResult = z.infer<typeof UndoResultSchema>;

export const parseKeyCheck = (raw: unknown) => KeyCheckSchema.parse(raw);
export const parseModels = (raw: unknown) => z.array(ModelInfoSchema).parse(raw);
export const parseChats = (raw: unknown) => z.array(ChatSummarySchema).parse(raw);
export const parseChat = (raw: unknown) => ChatSchema.parse(raw);
export const parseAnalystEvent = (raw: unknown) => AnalystEventSchema.parse(raw);
export const parseUndoResult = (raw: unknown) => UndoResultSchema.parse(raw);
export const parseChatId = (raw: unknown) => z.string().min(1).parse(raw);

const StatementProposalSchema = z.object({
  name: z.string(),
  isin: z.string().nullable(),
  matchedBy: z.enum(["isin", "name", "none"]),
  ledgerIsin: z.string().nullable(),
  ledgerName: z.string().nullable(),
  units: z.number().nullable(),
  ledgerUnits: z.number().nullable(),
  unitsDiffer: z.boolean(),
  price: z.number().nullable(),
  basis: z.string(),
  current: z.number().nullable(),
  currentSource: PriceSourceSchema.nullable(),
  problem: z.string().nullable(),
  selected: z.boolean(),
});
export type StatementProposal = z.infer<typeof StatementProposalSchema>;

const StatementResultSchema = z.object({
  fileName: z.string(),
  asOf: z.string().nullable(),
  year: z.number().nullable(),
  documentKind: z.string(),
  account: z.string().nullable(),
  notes: z.string(),
  problem: z.string().nullable(),
  proposals: z.array(StatementProposalSchema),
});
export type StatementResult = z.infer<typeof StatementResultSchema>;

const FxNeedSchema = z.object({
  currency: z.string(),
  year: z.number(),
  rows: z.number(),
  unconverted: z.number(),
  referenceRate: z.number().nullable(),
  ledgerRate: z.number().nullable(),
  manualRate: z.number().nullable(),
});
export type FxNeed = z.infer<typeof FxNeedSchema>;

const TransactionSchema = z.object({
  key: z.string(),
  nordnetId: z.string(),
  depot: z.string(),
  tradeDate: z.string(),
  bookingDate: z.string(),
  kind: TxKindSchema,
  rawType: z.string(),
  name: z.string(),
  isin: z.string(),
  instrumentType: z.string(),
  qty: z.number(),
  qtySigned: z.number(),
  totalQty: z.number().nullable(),
  purchaseValue: z.number().nullable(),
  verification: z.string(),
  amount: z.number(),
  currency: z.string(),
  fees: z.number(),
  cancelled: z.boolean(),
  text: z.string(),
});
export type Transaction = z.infer<typeof TransactionSchema>;

const InstrumentYearSchema = z.object({
  year: z.number(),
  qty: z.number(),
  cost: z.number(),
  purchases: z.number(),
  proceeds: z.number(),
  realised: z.number(),
  dividends: z.number(),
  withholding: z.number(),
  valueStart: z.number().nullable(),
  valueEnd: z.number().nullable(),
  lager: z.number().nullable(),
  unrealisedEnd: z.number().nullable(),
  unrealisedChange: z.number().nullable(),
  growth: z.number().nullable(),
  price: z.number().nullable(),
  priceSource: PriceSourceSchema.nullable(),
  priceNote: z.string().nullable(),
  market: MarketPriceSchema.nullable(),
  priceNeeded: z.boolean(),
});
export type InstrumentYear = z.infer<typeof InstrumentYearSchema>;

const InstrumentReportSchema = z.object({
  isin: z.string(),
  name: z.string(),
  symbol: SymbolInfoSchema.nullable(),
  classification: ClassificationSchema,
  classificationSource: ClassificationSourceSchema,
  onPositivliste: z.boolean(),
  lastTradePrice: z.number().nullable(),
  tradeCount: z.number(),
  warnings: z.array(z.string()),
  costNeeded: z.array(CostNeedSchema),
  years: z.array(InstrumentYearSchema),
});
export type InstrumentReport = z.infer<typeof InstrumentReportSchema>;

/** A sum over holdings: every known figure added up, and the holdings left out
 * because their figure is unknown (a missing price). Empty `missing` = complete. */
const FigureSchema = z.object({ value: z.number(), missing: z.array(z.string()) });
export type Figure = z.infer<typeof FigureSchema>;

const YearSummarySchema = z.object({
  year: z.number(),
  isCurrent: z.boolean(),
  growth: FigureSchema,
  realised: z.number(),
  lager: FigureSchema,
  lagerAktie: FigureSchema,
  lagerKapital: FigureSchema,
  unrealisedChange: FigureSchema,
  unrealisedEnd: FigureSchema,
  dividends: z.number(),
  withholding: z.number(),
  valueEnd: FigureSchema,
  missingPrices: z.array(z.string()),
});
export type YearSummary = z.infer<typeof YearSummarySchema>;

const ReportSchema = z.object({
  account: AccountSchema,
  currentYear: z.number(),
  years: z.array(YearSummarySchema),
  instruments: z.array(InstrumentReportSchema),
  fxNeeds: z.array(FxNeedSchema),
  warnings: z.array(z.string()),
});
export type Report = z.infer<typeof ReportSchema>;

const ImportRecordSchema = z.object({
  fileName: z.string(),
  importedAtUnix: z.number(),
  rows: z.number(),
  added: z.number(),
  updated: z.number(),
});

const PositivlisteSummarySchema = z.object({
  sourceFile: z.string(),
  importedAtUnix: z.number(),
  count: z.number(),
});

const StatusSchema = z.object({
  transactionCount: z.number(),
  accounts: z.array(AccountSchema),
  depots: z.array(DepotInfoSchema),
  imports: z.array(ImportRecordSchema),
  positivliste: PositivlisteSummarySchema.nullable(),
  marketUpdatedAt: z.number().nullable(),
  /** The statement reader's settings (the keys themselves never reach the interface). */
  reader: ReaderSettingsSchema,
  analyst: AnalystSettingsSchema,
  dataPath: z.string(),
});
export type Status = z.infer<typeof StatusSchema>;

const IngestResultSchema = z.object({
  fileName: z.string(),
  rows: z.number(),
  stats: z.object({ added: z.number(), updated: z.number(), unchanged: z.number() }),
  warnings: z.array(z.string()),
});
export type IngestResult = z.infer<typeof IngestResultSchema>;

const FxFetchSchema = z.object({ currencies: z.array(z.string()), days: z.number() });

export const parseStatus = (raw: unknown) => StatusSchema.parse(raw);
export const parseReport = (raw: unknown) => ReportSchema.parse(raw);
export const parseTransactions = (raw: unknown) => z.array(TransactionSchema).parse(raw);
export const parseIngestResult = (raw: unknown) => IngestResultSchema.parse(raw);
export const parsePositivlisteSummary = (raw: unknown) => PositivlisteSummarySchema.parse(raw);
export const parsePriceUpdate = (raw: unknown) => PriceUpdateSchema.parse(raw);
export const parseFxFetch = (raw: unknown) => FxFetchSchema.parse(raw);
export const parseStatementResult = (raw: unknown) => StatementResultSchema.parse(raw);

/** A command that answers with a count. */
export function parseCommandCount(raw: unknown): number {
  return z.number().int().nonnegative().parse(raw);
}

/** A command that answers with nothing (Rust's `()`). */
export function parseNothing(raw: unknown): void {
  z.null().or(z.undefined()).parse(raw);
}

// ---------------------------------------------------------------------------
// Sync (Settings → Sync)
// ---------------------------------------------------------------------------

export const CodeRoleSchema = z.enum(["invite", "join"]);
export type CodeRole = z.infer<typeof CodeRoleSchema>;

const ReasonSchema = z.enum([
  "blocked",
  "notListening",
  "notAnswering",
  "otherNetwork",
  "notRunning",
  "noAddress",
  "notOfCollection",
  "otherVersion",
  "codeUsed",
  "wrongDevice",
  "broken",
]);

/** A reason a device can't be reached, said once, beside its fix. */
const ExplainedSchema = z.object({
  reason: ReasonSchema,
  says: z.string(),
  fix: z.string(),
  opensSettings: z.boolean(),
});
export type Explained = z.infer<typeof ExplainedSchema>;

const ShownCodeSchema = z.object({ text: z.string(), svg: z.string(), expiresAt: z.number(), role: CodeRoleSchema });
export type ShownCode = z.infer<typeof ShownCodeSchema>;

const SyncDeviceSchema = z.object({
  key: z.string(),
  short: z.string(),
  name: z.string(),
  thisDevice: z.boolean(),
  lastSynced: z.number().nullable(),
  lastReachedUs: z.number().nullable(),
  problem: ExplainedSchema.nullable(),
});
export type SyncDevice = z.infer<typeof SyncDeviceSchema>;

const SyncStatusSchema = z.object({
  name: z.string(),
  devices: z.array(SyncDeviceSchema),
  port: z.number().nullable(),
  hasData: z.boolean(),
  shown: ShownCodeSchema.nullable(),
});
export type SyncStatus = z.infer<typeof SyncStatusSchema>;

const SyncResultSchema = z.object({ key: z.string(), problem: ExplainedSchema.nullable() });

const CodePreviewSchema = z.object({
  name: z.string(),
  role: CodeRoleSchema,
  replacesData: z.boolean(),
  expiresAt: z.number(),
});
export type CodePreview = z.infer<typeof CodePreviewSchema>;

const UseCodeResultSchema = z.object({
  used: z.object({ joined: z.boolean(), name: z.string() }).nullable(),
  problem: ExplainedSchema.nullable(),
});

const SyncCheckSchema = z.object({
  addresses: z.array(z.string()),
  port: z.number().nullable(),
  listenError: z.string().nullable(),
  answering: z.array(z.string()),
  devices: z.array(
    z.object({
      name: z.string(),
      kind: z.enum(["collection", "lastCode"]),
      addresses: z.array(z.string()),
      answeredSearch: z.boolean(),
      reached: z.boolean(),
      reason: ReasonSchema.nullable(),
      lastSynced: z.number().nullable(),
      lastReachedUs: z.number().nullable(),
    }),
  ),
  problems: z.array(z.object({ explained: ExplainedSchema, devices: z.array(z.string()) })),
});
export type SyncCheck = z.infer<typeof SyncCheckSchema>;

export const parseSyncStatus = (raw: unknown) => SyncStatusSchema.parse(raw);
export const parseSyncResults = (raw: unknown) => z.array(SyncResultSchema).parse(raw);
export const parseShownCode = (raw: unknown) => ShownCodeSchema.parse(raw);
export const parseCodePreview = (raw: unknown) => CodePreviewSchema.parse(raw);
export const parseUseCodeResult = (raw: unknown) => UseCodeResultSchema.parse(raw);
export const parseSyncCheck = (raw: unknown) => SyncCheckSchema.parse(raw);

// ---------------------------------------------------------------------------
// Diagnostics (Settings → Diagnostics)
// ---------------------------------------------------------------------------

const DiagnosticEntrySchema = z.object({ at: z.number(), kind: z.string(), message: z.string() });
export type DiagnosticEntry = z.infer<typeof DiagnosticEntrySchema>;

export const parseDiagnostics = (raw: unknown) => z.array(DiagnosticEntrySchema).parse(raw);
