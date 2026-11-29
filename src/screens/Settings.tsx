import { useEffect, useMemo, useState } from "react";
import { getVersion } from "@tauri-apps/api/app";
import {
  api,
  errorMessage,
  PROVIDER_LABEL,
  type KeyCheck,
  type ModelInfo,
  type ReaderProvider,
  type Status,
} from "../api";
import { ReaderProviderSchema } from "../lib/schemas";
import { Link } from "../router";

/** The settings' sections, in their fixed order. */
// Spec: UI-8, dial.SEC-5
export const SECTIONS = [
  { to: "/settings/statements", label: "Statements", about: "The service and model that read statements" },
  { to: "/settings/analyst", label: "Analyst", about: "The analyst's OpenRouter key and model" },
  { to: "/settings/sync", label: "Sync", about: "Pairing and syncing your devices" },
  { to: "/settings/diagnostics", label: "Diagnostics", about: "What went wrong, to read and pass on" },
] as const;

/** The app's name, version and build, at the foot of the list of sections. */
// Spec: dial.SEC-10
export function AboutApp({ status }: { status: Status }) {
  const [version, setVersion] = useState<string | null>(null);
  useEffect(() => {
    getVersion().then(setVersion, () => setVersion(null));
  }, []);
  return (
    <div className="settings-about small muted">
      <div>
        <strong>Wallstreet</strong> {version ?? ""}
        {import.meta.env.DEV ? " (development)" : ""}
      </div>
      <div className="mono">build {__BUILD__}</div>
      <div className="mono break" title="Everything is kept in this one SQLite database, settings and API keys included.">
        {status.dataPath}
      </div>
    </div>
  );
}

/** The service and model that read statements. Its OpenRouter key is the analyst's. */
// Spec: STM-9, dial.CHG-1, dial.CHG-2, dial.CHG-6
export function StatementsSettings({ status, onChanged }: { status: Status; onChanged: () => void }) {
  const reader = status.reader;
  const [model, setModel] = useState(reader.modelOverride ?? "");
  useEffect(() => setModel(reader.modelOverride ?? ""), [reader.provider, reader.modelOverride]);
  const [error, setError] = useState<string | null>(null);
  const run = (p: Promise<unknown>) =>
    p.then(
      () => {
        setError(null);
        onChanged();
      },
      (e) => setError(errorMessage(e)),
    );
  const saveModel = () => {
    if (model.trim() !== (reader.modelOverride ?? "")) run(api.setReader(reader.provider, model.trim() || null));
  };

  return (
    <section className="settings-section">
      <h2>Statements</h2>
      <p className="muted">
        Statements dropped on the Data page are read by a language model, through the service chosen here and with your
        own API key. Each file is sent to that service and nowhere else.
      </p>

      <div className="setting">
        <label className="field">
          <span>Read with</span>
          <select
            value={reader.provider}
            onChange={(e) => run(api.setReader(ReaderProviderSchema.parse(e.target.value), null))}
          >
            <option value="openRouter">OpenRouter</option>
            <option value="anthropic">Anthropic API</option>
          </select>
        </label>
      </div>

      <div className="setting">
        <label className="field">
          <span>Model</span>
          <input
            className="mono"
            placeholder={reader.defaultModel}
            value={model}
            onChange={(e) => setModel(e.target.value)}
            onBlur={saveModel}
            onKeyDown={(e) => e.key === "Enter" && e.currentTarget.blur()}
          />
        </label>
        <div className="setting-note">
          In use: <span className="mono">{reader.model}</span>
          {reader.modelOverride != null && (
            <button className="btn small ghost" onClick={() => run(api.setReader(reader.provider, null))}>
              Use the default ({reader.defaultModel})
            </button>
          )}
        </div>
      </div>

      {reader.provider === "openRouter" ? (
        <div className="setting">
          <div className="field">
            <span>OpenRouter API key</span>
            <div className="setting-note">
              {reader.openrouterKeyTail ? (
                <>
                  Uses the analyst's key, ending in <span className="mono">{reader.openrouterKeyTail}</span>.
                </>
              ) : (
                <>Uses the analyst's key, which isn't set yet.</>
              )}{" "}
              {/* Spec: dial.SEC-9 */}
              <Link to="/settings/analyst">Set it under Analyst</Link>
            </div>
          </div>
        </div>
      ) : (
        <KeyField provider="anthropic" tail={reader.anthropicKeyTail} onChanged={onChanged} />
      )}
      {error && <div className="small neg">{error}</div>}
    </section>
  );
}

/** An API key: saved explicitly, then checked with its service; shown only by its last four characters. */
// Spec: STM-3, dial.CHG-3, dial.CHG-4, dial.CHG-5, counsel.SET-1, counsel.SET-2, counsel.SET-7
function KeyField({ provider, tail, onChanged }: { provider: ReaderProvider; tail: string | null; onChanged: () => void }) {
  const [key, setKey] = useState("");
  const [replacing, setReplacing] = useState(false);
  const [removing, setRemoving] = useState(false);
  const [busy, setBusy] = useState(false);
  const [check, setCheck] = useState<KeyCheck | null>(null);
  const [error, setError] = useState<string | null>(null);
  const label = `${PROVIDER_LABEL[provider]} API key`;

  const save = async () => {
    if (!key.trim()) return;
    setBusy(true);
    setError(null);
    setCheck(null);
    try {
      await api.setApiKey(provider, key);
      setKey("");
      setReplacing(false);
      onChanged();
      setCheck(await api.checkApiKey(provider));
    } catch (e) {
      setError(errorMessage(e));
    }
    setBusy(false);
  };
  const remove = async () => {
    setRemoving(false);
    setCheck(null);
    try {
      await api.setApiKey(provider, null);
      onChanged();
    } catch (e) {
      setError(errorMessage(e));
    }
  };

  return (
    <div className="setting">
      <div className="field">
        <span>{label}</span>
        {tail && !replacing ? (
          <div className="key-set">
            <span className="mono">•••• {tail}</span>
            <button className="btn small ghost" onClick={() => setReplacing(true)}>
              Replace
            </button>
            <button className="btn small ghost" onClick={() => setRemoving(true)}>
              Remove
            </button>
          </div>
        ) : (
          <div className="key-set">
            <input
              type="password"
              placeholder={provider === "openRouter" ? "sk-or-…" : "sk-ant-…"}
              value={key}
              onChange={(e) => setKey(e.target.value)}
              onKeyDown={(e) => e.key === "Enter" && void save()}
              aria-label={label}
              autoComplete="off"
            />
            <button className="btn small" disabled={!key.trim() || busy} onClick={() => void save()}>
              {busy ? "Checking…" : "Save"}
            </button>
            {replacing && (
              <button className="btn small ghost" onClick={() => setReplacing(false)}>
                Cancel
              </button>
            )}
          </div>
        )}
      </div>
      {check && (
        <div className={check.accepted ? "setting-note pos" : "setting-note neg"}>
          {check.accepted
            ? `Accepted by ${PROVIDER_LABEL[provider]}.${
                check.creditRemaining != null ? ` Credit left: $${check.creditRemaining.toFixed(2)}.` : ""
              }`
            : `Not accepted: ${check.reason ?? "no reason given"}`}
        </div>
      )}
      {removing && (
        <div className="callout warn small" role="alertdialog" aria-label="Remove the key">
          <span>
            Remove the {label}? It is deleted from this device, and {provider === "openRouter" ? "the analyst and " : ""}
            reading statements with {PROVIDER_LABEL[provider]} stop until a key is saved again.
          </span>
          <div className="row">
            <button className="btn small danger" onClick={() => void remove()}>
              Remove
            </button>
            <button className="btn small ghost" onClick={() => setRemoving(false)} autoFocus>
              Keep it
            </button>
          </div>
        </div>
      )}
      {error && <div className="setting-note neg">{error}</div>}
    </div>
  );
}

const usd = (n: number | null) => (n == null ? "–" : n === 0 ? "free" : `$${n < 1 ? n.toFixed(2) : n.toFixed(n < 10 ? 2 : 0)}`);
/** The analyst's section: what is sent where, the OpenRouter key and the model. */
// Spec: counsel.SET-3, counsel.SET-4, counsel.SET-5, counsel.SET-6
export function AnalystSettings({ status, onChanged }: { status: Status; onChanged: () => void }) {
  const analyst = status.analyst;
  const [models, setModels] = useState<ModelInfo[] | null>(null);
  const [loadError, setLoadError] = useState<string | null>(null);
  const [search, setSearch] = useState("");
  const [error, setError] = useState<string | null>(null);

  // The list is fetched each time the section opens.
  useEffect(() => {
    let live = true;
    api.analystModels().then(
      (list) => {
        if (!live) return;
        setModels(list);
        onChanged();
      },
      (e) => live && setLoadError(errorMessage(e)),
    );
    return () => {
      live = false;
    };
    // Only when the section opens; onChanged reloads the status (modelMissing).
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  const shown = useMemo(() => {
    const q = search.trim().toLowerCase();
    const list = models ?? [];
    return q ? list.filter((m) => `${m.name} ${m.id} ${m.provider}`.toLowerCase().includes(q)) : list;
  }, [models, search]);

  const choose = (id: string) =>
    api.setAnalystModel(id).then(
      () => {
        setError(null);
        onChanged();
      },
      (e) => setError(errorMessage(e)),
    );

  return (
    <section className="settings-section">
      <h2>Analyst</h2>
      <p className="muted">
        The analyst answers questions about your accounts and can make changes you ask for. It runs on a model you choose
        on OpenRouter, with your own key, so you pay OpenRouter for what it uses.
      </p>
      <p className="small privacy-note">
        What the analyst reads from Wallstreet to answer you (your transactions, holdings and figures) is sent to
        OpenRouter and to the provider of the chosen model. Nothing is sent until you send a message.
      </p>

      <KeyField provider="openRouter" tail={analyst.keyTail} onChanged={onChanged} />

      <div className="setting">
        <div className="field">
          <span>Model</span>
          <div className="setting-note">
            {analyst.model ? (
              <>
                In use: <span className="mono">{analyst.model}</span>
              </>
            ) : (
              "None chosen yet: pick one below."
            )}
          </div>
        </div>
        {analyst.modelMissing && analyst.model && (
          <div className="callout warn small">
            OpenRouter no longer offers <span className="mono">{analyst.model}</span>. Choose another model before the
            analyst answers again.
          </div>
        )}
        {loadError ? (
          <div className="setting-note neg">
            The list of models couldn't be fetched: {loadError}
            {analyst.model ? " The chosen model stays." : ""}
          </div>
        ) : models == null ? (
          <div className="setting-note muted">Fetching the models OpenRouter offers…</div>
        ) : (
          <>
            <input
              className="model-search"
              type="search"
              placeholder={`Search ${models.length} models that can use tools`}
              value={search}
              onChange={(e) => setSearch(e.target.value)}
              aria-label="Search models"
            />
            <div className="model-list" role="radiogroup" aria-label="Model">
              {shown.slice(0, 200).map((m) => (
                <label key={m.id} className={m.id === analyst.model ? "model chosen" : "model"}>
                  <input
                    type="radio"
                    name="analyst-model"
                    checked={m.id === analyst.model}
                    onChange={() => void choose(m.id)}
                  />
                  <span className="model-name">
                    {m.name}
                    <span className="muted small"> · {m.provider}</span>
                  </span>
                  <span className="model-meta small muted">
                    {usd(m.promptPerMillion)} in · {usd(m.completionPerMillion)} out per million tokens
                  </span>
                </label>
              ))}
              {shown.length === 0 && <div className="muted small">No model matches.</div>}
            </div>
          </>
        )}
      </div>
      {error && <div className="small neg">{error}</div>}
    </section>
  );
}
