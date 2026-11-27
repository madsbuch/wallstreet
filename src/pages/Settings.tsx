import { useEffect, useState } from "react";
import { api, errorMessage, PROVIDER_LABEL, type ReaderProvider, type ReaderSettings, type Status } from "../api";

/** Settings: how statements are read. The only place the service, key and model are set. */
// Spec: UI-1, STM-9
export function Settings({ status, onChanged }: { status: Status; onChanged: () => void }) {
  return (
    <div className="stack">
      <section className="card statements">
        <h2>Reading statements</h2>
        <p className="muted">
          Statements dropped on the Data page are read by a language model through the service chosen here, with your
          own API key. Each key is kept on this device only and never shown again.
        </p>
        <ReaderSettingsPanel reader={status.reader} onChanged={onChanged} />
      </section>
      <section className="card">
        <h2>Storage</h2>
        <dl className="kv">
          <dt>Database</dt>
          <dd className="mono small break">{status.dataPath}</dd>
        </dl>
        <p className="muted small">
          Everything is kept in this one SQLite database, settings and API keys included, readable only by you.
        </p>
      </section>
    </div>
  );
}

/** The service that reads statements, its API key and the model. Keys are write-only. */
// Spec: STM-3, STM-9
function ReaderSettingsPanel({ reader, onChanged }: { reader: ReaderSettings; onChanged: () => void }) {
  const [key, setKey] = useState("");
  const [model, setModel] = useState(reader.modelOverride ?? "");
  useEffect(() => setModel(reader.modelOverride ?? ""), [reader.provider, reader.modelOverride]);
  const [error, setError] = useState<string | null>(null);
  const keySet = reader.provider === "openRouter" ? reader.openrouterKeySet : reader.anthropicKeySet;
  const run = (p: Promise<unknown>) =>
    p.then(() => {
      setError(null);
      onChanged();
    }, (e) => setError(errorMessage(e)));

  const choose = (provider: ReaderProvider) => {
    setModel("");
    run(api.setReader(provider, null));
  };
  const saveModel = () => {
    if (model.trim() !== (reader.modelOverride ?? "")) run(api.setReader(reader.provider, model.trim() || null));
  };
  const saveKey = () => {
    if (!key.trim()) return;
    run(api.setApiKey(reader.provider, key).then(() => setKey("")));
  };

  return (
    <div className="reader-settings">
      <label className="field">
        <span>Read with</span>
        <select value={reader.provider} onChange={(e) => choose(e.target.value as ReaderProvider)}>
          <option value="openRouter">OpenRouter</option>
          <option value="anthropic">Anthropic API</option>
        </select>
      </label>
      <label className="field">
        <span>Model</span>
        <input
          className="mono"
          placeholder={reader.defaultModel}
          value={model}
          onChange={(e) => setModel(e.target.value)}
          onBlur={saveModel}
          onKeyDown={(e) => e.key === "Enter" && (e.target as HTMLInputElement).blur()}
          aria-label="Model"
        />
      </label>
      <label className="field">
        <span>{PROVIDER_LABEL[reader.provider]} API key</span>
        {keySet ? (
          <div className="key-set">
            <span className="pos small">Saved on this device</span>
            <button className="btn small ghost" onClick={() => run(api.setApiKey(reader.provider, null))}>
              Remove
            </button>
          </div>
        ) : (
          <div className="key-set">
            <input
              type="password"
              placeholder={reader.provider === "openRouter" ? "sk-or-…" : "sk-ant-…"}
              value={key}
              onChange={(e) => setKey(e.target.value)}
              onKeyDown={(e) => e.key === "Enter" && saveKey()}
              aria-label={`${PROVIDER_LABEL[reader.provider]} API key`}
            />
            <button className="btn small" disabled={!key.trim()} onClick={saveKey}>
              Save
            </button>
          </div>
        )}
      </label>
      {error && <span className="small neg">{error}</span>}
    </div>
  );
}

