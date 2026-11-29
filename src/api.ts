// Typed wrappers around the Tauri commands in `src-tauri/src/lib.rs`.
// Money is in øre and quantities are in micro-units, matching the Lean model.

import { Channel, invoke as tauriInvoke, type InvokeArgs, type InvokeOptions } from "@tauri-apps/api/core";
import { describe, logError } from "./lib/log";

import {
  parseAnalystEvent,
  parseChat,
  parseChatId,
  parseChats,
  parseCommandCount,
  parseKeyCheck,
  parseModels,
  parseUndoResult,
  parseFxFetch,
  parseIngestResult,
  parseNothing,
  parsePositivlisteSummary,
  parsePriceUpdate,
  parseReport,
  parseStatementResult,
  parseStatus,
  parseTransactions,
  parseSyncStatus,
  parseSyncResults,
  parseShownCode,
  parseCodePreview,
  parseUseCodeResult,
  parseSyncCheck,
  parseDiagnostics,
  type Classification,
  type CodeRole,
  type DepotKind,
  type ReaderProvider,
  type AnalystEvent,
} from "./lib/schemas";

// The types come from the schemas that check them (src/lib/schemas.ts).
export type {
  Account,
  AnalystEvent,
  AnalystSettings,
  Chat,
  ChatItem,
  ChatSummary,
  KeyCheck,
  ModelInfo,
  UndoResult,
  Classification,
  CodePreview,
  CodeRole,
  CostNeed,
  DepotInfo,
  DepotKind,
  DiagnosticEntry,
  Explained,
  Figure,
  FxNeed,
  IngestResult,
  InstrumentReport,
  InstrumentYear,
  PriceUpdate,
  ReaderProvider,
  ReaderSettings,
  Report,
  StatementProposal,
  StatementResult,
  Status,
  ShownCode,
  SyncCheck,
  SyncDevice,
  SyncStatus,
  Transaction,
  TxKind,
  YearSummary,
} from "./lib/schemas";

// Spec: ACC-1
export const DEPOT_KIND_LABEL: Record<DepotKind, string> = {
  frit: "Frit depot",
  aktiesparekonto: "Aktiesparekonto",
  ratepension: "Ratepension",
  livrente: "Livrente",
  aldersopsparing: "Aldersopsparing",
  excluded: "Excluded",
};

export const PROVIDER_LABEL: Record<ReaderProvider, string> = { openRouter: "OpenRouter", anthropic: "Anthropic" };

/** Every command goes through here: one that fails is noted in the diagnostics
 * log (DGN-4). The answer is unchecked until the caller parses it. */
// Spec: DGN-4
async function invoke(cmd: string, args?: InvokeArgs, options?: InvokeOptions): Promise<unknown> {
  try {
    return await tauriInvoke(cmd, args, options);
  } catch (e) {
    logError("command", `${cmd}: ${describe(e)}`);
    throw e;
  }
}

/** Send a file to Rust as a raw binary body (no JSON/base64 round trip). The
 * answer is unchecked until the caller parses it. */
async function sendFile(cmd: string, file: File): Promise<unknown> {
  const bytes = new Uint8Array(await file.arrayBuffer());
  return invoke(cmd, bytes, { headers: { "x-file-name": encodeURIComponent(file.name) } });
}

// Spec: keel.JSN-2
// Every command's answer goes through its schema; nothing is taken on trust.
export const api = {
  status: async () => parseStatus(await invoke("get_status")),
  report: async (account: string) => parseReport(await invoke("get_report", { account })),
  transactions: async () => parseTransactions(await invoke("list_transactions")),
  ingestTransactions: async (file: File) => parseIngestResult(await sendFile("ingest_transactions", file)),
  ingestPositivliste: async (file: File) => parsePositivlisteSummary(await sendFile("ingest_positivliste", file)),
  setClassification: async (isin: string, classification: Classification | null) =>
    parseNothing(await invoke("set_classification", { isin, classification })),
  setPrice: async (isin: string, year: number, price: number | null) =>
    parseNothing(await invoke("set_price", { isin, year, price })),
  setDepotKind: async (depot: string, kind: DepotKind) => parseNothing(await invoke("set_depot_kind", { depot, kind })),
  setDepotLabel: async (depot: string, label: string | null) =>
    parseNothing(await invoke("set_depot_label", { depot, label })),
  /** `rate` in micro-DKK per unit of currency. */
  setFxRate: async (currency: string, year: number, rate: number | null) =>
    parseNothing(await invoke("set_fx_rate", { currency, year, rate })),
  setTransferCost: async (key: string, cost: number | null) =>
    parseNothing(await invoke("set_transfer_cost", { key, cost })),
  updateMarketPrices: async () => parsePriceUpdate(await invoke("update_market_prices")),
  /** ECB reference rates for every currency and year the ledger needs. */
  fetchFxRates: async () => parseFxFetch(await invoke("fetch_fx_rates")),
  setSymbol: async (isin: string, symbol: string | null) => parseNothing(await invoke("set_symbol", { isin, symbol })),
  setApiKey: async (provider: ReaderProvider, key: string | null) =>
    parseNothing(await invoke("set_api_key", { provider, key })),
  setReader: async (provider: ReaderProvider, model: string | null) =>
    parseNothing(await invoke("set_reader", { provider, model })),
  /** Sends the file to the chosen service to be read; registers nothing. */
  readStatement: async (file: File) => parseStatementResult(await sendFile("read_statement", file)),
  registerStatementPrices: async (confirmed: { isin: string; year: number; price: number; note: string }[]) =>
    parseCommandCount(await invoke("register_statement_prices", { confirmed })),
  clearTransactions: async () => parseNothing(await invoke("clear_transactions")),

  // Spec: dial.CHG-3, counsel.SET-2
  checkApiKey: async (provider: ReaderProvider) => parseKeyCheck(await invoke("check_api_key", { provider })),

  // The analyst (Counsel).
  analystModels: async () => parseModels(await invoke("analyst_models")),
  setAnalystModel: async (model: string | null) => parseNothing(await invoke("set_analyst_model", { model })),
  chats: async () => parseChats(await invoke("analyst_chats")),
  chat: async (id: string) => parseChat(await invoke("analyst_chat", { id })),
  renameChat: async (id: string, title: string) => parseNothing(await invoke("analyst_rename", { id, title })),
  deleteChat: async (id: string) => parseNothing(await invoke("analyst_delete", { id })),
  /** Sends a message and streams the answer to `onEvent`; resolves with the chat's id once the answer ends. */
  send: async (chatId: string | null, text: string, context: SendContext, onEvent: (e: AnalystEvent) => void) => {
    const channel = new Channel<unknown>();
    channel.onmessage = (raw) => onEvent(parseAnalystEvent(raw));
    return parseChatId(await invoke("analyst_send", { chatId, text, context, onEvent: channel }));
  },
  stop: async (chatId: string) => parseNothing(await invoke("analyst_stop", { chatId })),
  undo: async (changeId: string) => parseUndoResult(await invoke("analyst_undo", { changeId })),
  confirm: async (changeId: string, accept: boolean) =>
    parseNothing(await invoke("analyst_confirm", { changeId, accept })),

  // Sync with the other devices (Tandem).
  syncStatus: async () => parseSyncStatus(await invoke("sync_status")),
  syncNow: async () => parseSyncResults(await invoke("sync_now")),
  showCode: async (role: CodeRole) => parseShownCode(await invoke("sync_show_code", { role })),
  cancelCode: async () => parseNothing(await invoke("sync_cancel_code")),
  /** What using a code would do, for the user to agree to first. */
  readCode: async (text: string) => parseCodePreview(await invoke("sync_read_code", { text })),
  useCode: async (text: string) => parseUseCodeResult(await invoke("sync_use_code", { text })),
  checkConnection: async () => parseSyncCheck(await invoke("sync_check")),
  openNetworkSettings: async () => parseNothing(await invoke("sync_open_network_settings")),

  // Diagnostics.
  diagnostics: async () => parseDiagnostics(await invoke("diagnostics_list")),
  diagnosticsClear: async () => parseNothing(await invoke("diagnostics_clear")),
};

/** What the user has open as they send a message, and their time (counsel.DAT-8, counsel.IDN-3). */
export interface SendContext {
  path: string;
  item: string | null;
  timeZone: string;
  now: string;
}

export function errorMessage(e: unknown): string {
  return typeof e === "string" ? e : e instanceof Error ? e.message : JSON.stringify(e);
}
