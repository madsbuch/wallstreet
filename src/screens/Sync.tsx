import { useCallback, useEffect, useRef, useState } from "react";
import jsQR from "jsqr";
import {
  api,
  errorMessage,
  type CodePreview,
  type CodeRole,
  type Explained,
  type SyncCheck,
  type SyncStatus,
} from "../api";

const when = (unix: number | null) => (unix == null ? "never" : new Date(unix * 1000).toLocaleString());

/** A reason a device can't be reached, beside what to do about it. */
// Spec: tandem.SYN-24, tandem.SYN-29
function ProblemNote({ explained, devices }: { explained: Explained; devices?: string[] }) {
  return (
    <div className="callout warn small sync-problem">
      <div>
        <strong>{explained.says}</strong>
        {devices && devices.length > 0 && <span className="muted"> ({devices.join(", ")})</span>}
      </div>
      <div>
        {explained.fix}
        {explained.opensSettings && (
          <>
            {" "}
            <button className="btn small" onClick={() => void api.openNetworkSettings()}>
              Open the setting
            </button>
          </>
        )}
      </div>
    </div>
  );
}

/** Problems from several devices, each reason said once. */
function Problems({ list }: { list: { explained: Explained; device: string }[] }) {
  const grouped = new Map<string, { explained: Explained; devices: string[] }>();
  for (const p of list) {
    const g = grouped.get(p.explained.reason) ?? { explained: p.explained, devices: [] };
    g.devices.push(p.device);
    grouped.set(p.explained.reason, g);
  }
  return (
    <>
      {[...grouped.values()].map((g) => (
        <ProblemNote key={g.explained.reason} explained={g.explained} devices={g.devices} />
      ))}
    </>
  );
}

/** Reads a QR code with the camera (a phone's, or a computer's webcam). */
// Spec: tandem.SYN-21
function Scanner({ onCode }: { onCode: (text: string) => void }) {
  const video = useRef<HTMLVideoElement>(null);
  const [error, setError] = useState<string | null>(null);
  useEffect(() => {
    let stream: MediaStream | null = null;
    let frame = 0;
    let live = true;
    const canvas = document.createElement("canvas");
    const look = () => {
      const v = video.current;
      const ctx = canvas.getContext("2d", { willReadFrequently: true });
      if (live && v && ctx && v.readyState >= 2 && v.videoWidth > 0) {
        canvas.width = v.videoWidth;
        canvas.height = v.videoHeight;
        ctx.drawImage(v, 0, 0);
        const img = ctx.getImageData(0, 0, canvas.width, canvas.height);
        const found = jsQR(img.data, img.width, img.height);
        if (found?.data) {
          live = false;
          onCode(found.data);
          return;
        }
      }
      if (live) frame = requestAnimationFrame(look);
    };
    if (!navigator.mediaDevices?.getUserMedia) {
      setError("This device offers no camera here. Paste the code instead.");
      return;
    }
    navigator.mediaDevices.getUserMedia({ video: { facingMode: "environment" } }).then(
      (s) => {
        stream = s;
        if (!live) {
          s.getTracks().forEach((t) => t.stop());
          return;
        }
        if (video.current) {
          video.current.srcObject = s;
          void video.current.play();
        }
        frame = requestAnimationFrame(look);
      },
      (e) => setError(`The camera couldn't be opened (${errorMessage(e)}). Paste the code instead.`),
    );
    return () => {
      live = false;
      cancelAnimationFrame(frame);
      stream?.getTracks().forEach((t) => t.stop());
    };
  }, [onCode]);
  return error ? (
    <div className="setting-note neg">{error}</div>
  ) : (
    <video ref={video} className="sync-camera" muted playsInline aria-label="Camera" />
  );
}

type Mode =
  | { kind: "idle" }
  | { kind: "consentToShow" }
  | { kind: "scan"; role: CodeRole }
  | { kind: "confirm"; text: string; preview: CodePreview }
  | { kind: "working"; what: string };

/** Settings → Sync: this device and the others, pairing, syncing and the connection check. */
// Spec: UI-8, tandem.SYN-9, tandem.SYN-21, tandem.SYN-22, tandem.SYN-23, tandem.SYN-28
export function SyncSettings({ onChanged }: { onChanged: () => void }) {
  const [status, setStatus] = useState<SyncStatus | null>(null);
  const [mode, setMode] = useState<Mode>({ kind: "idle" });
  const [paste, setPaste] = useState("");
  const [note, setNote] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [problems, setProblems] = useState<{ explained: Explained; device: string }[]>([]);
  const [check, setCheck] = useState<SyncCheck | null>(null);
  const [checking, setChecking] = useState(false);
  const [now, setNow] = useState(() => Date.now() / 1000);

  const load = useCallback(() => {
    api.syncStatus().then(
      (s) => {
        setStatus(s);
        setError(null);
      },
      (e) => setError(errorMessage(e)),
    );
  }, []);
  useEffect(() => {
    load();
    const t = setInterval(() => {
      load();
      setNow(Date.now() / 1000);
    }, 2000);
    return () => clearInterval(t);
  }, [load]);

  const others = status?.devices.filter((d) => !d.thisDevice) ?? [];
  const nameOf = (key: string) => status?.devices.find((d) => d.key === key)?.name ?? "A device";

  const syncNow = async () => {
    setMode({ kind: "working", what: "Syncing…" });
    setNote(null);
    try {
      const results = await api.syncNow();
      setProblems(results.flatMap((r) => (r.problem ? [{ explained: r.problem, device: nameOf(r.key) }] : [])));
      if (results.length === 0) setNote("There is no other device to sync with yet.");
      else if (results.every((r) => !r.problem)) setNote("Synced.");
      onChanged();
    } catch (e) {
      setError(errorMessage(e));
    }
    setMode({ kind: "idle" });
    load();
  };

  const show = async (role: CodeRole) => {
    setNote(null);
    setProblems([]);
    try {
      await api.showCode(role);
      setMode({ kind: "idle" });
      load();
    } catch (e) {
      setError(errorMessage(e));
    }
  };

  const submit = async (text: string) => {
    setMode({ kind: "working", what: "Connecting…" });
    try {
      const r = await api.useCode(text);
      if (r.used) {
        setNote(r.used.joined ? `This device joined ${r.used.name}'s devices.` : `${r.used.name} joined this device's.`);
        setProblems([]);
        onChanged();
      } else if (r.problem) {
        setProblems([{ explained: r.problem, device: "the device showing the code" }]);
      }
    } catch (e) {
      setError(errorMessage(e));
    }
    setMode({ kind: "idle" });
    setPaste("");
    load();
  };

  /** A code was scanned or pasted: check it fits what the user set out to do, and ask first if it replaces data. */
  const read = async (text: string, want: CodeRole) => {
    try {
      const preview = await api.readCode(text);
      // Joining: the other shows an invitation. Adding: the other shows a request to join.
      const expected: CodeRole = want === "join" ? "invite" : "join";
      if (preview.role !== expected) {
        setError(
          preview.role === "invite"
            ? `${preview.name} shows a code to add a device. To join it, choose "Join another device" here.`
            : `${preview.name} shows a code to join another device. To add it, choose "Add a device" here.`,
        );
        setMode({ kind: "idle" });
        return;
      }
      setError(null);
      if (preview.replacesData) setMode({ kind: "confirm", text, preview });
      else void submit(text);
    } catch (e) {
      setError(errorMessage(e));
      setMode({ kind: "idle" });
    }
  };

  const runCheck = async () => {
    setChecking(true);
    try {
      setCheck(await api.checkConnection());
    } catch (e) {
      setError(errorMessage(e));
    }
    setChecking(false);
  };

  const shown = status?.shown ?? null;
  const left = shown ? Math.max(0, Math.round(shown.expiresAt - now)) : 0;
  const scanRole = mode.kind === "scan" ? mode.role : null;
  const readRef = useRef(read);
  useEffect(() => {
    readRef.current = read;
  });
  const onScanned = useCallback(
    (text: string) => {
      if (scanRole) void readRef.current(text, scanRole);
    },
    [scanRole],
  );

  return (
    <section className="settings-section">
      <h2>Sync</h2>
      <p className="muted">
        Your devices keep the same ledger, settings and analyst chats by syncing with each other on the local network.
        Nothing goes through a server, and the connection between them is encrypted.
      </p>

      <div className="setting">
        <div className="field">
          <span>Devices</span>
          {status == null ? (
            <div className="setting-note muted">…</div>
          ) : (
            <ul className="sync-devices">
              {status.devices.map((d) => (
                <li key={d.key}>
                  <div>
                    <strong>{d.name}</strong> <span className="muted small mono">{d.short}</span>
                    {d.thisDevice && <span className="small muted"> · this device</span>}
                  </div>
                  {!d.thisDevice && (
                    <div className="small muted">
                      Synced: {when(d.lastSynced)} · Last reached this device: {when(d.lastReachedUs)}
                    </div>
                  )}
                  {d.problem && <ProblemNote explained={d.problem} />}
                </li>
              ))}
            </ul>
          )}
        </div>
        <div className="row">
          <button className="btn small" disabled={mode.kind === "working" || others.length === 0} onClick={() => void syncNow()}>
            Sync now
          </button>
          {mode.kind === "working" && <span className="small muted">{mode.what}</span>}
        </div>
        {note && <div className="setting-note pos">{note}</div>}
        <Problems list={problems} />
      </div>

      <div className="setting">
        <div className="field">
          <span>Add a device</span>
          <div className="setting-note">
            Show a code here and scan it on the other device, or scan the code the other device shows. A code works for one
            device, for ten minutes.
          </div>
        </div>
        <div className="row">
          <button className="btn small" onClick={() => void show("invite")}>
            Show a code
          </button>
          <button className="btn small ghost" onClick={() => setMode({ kind: "scan", role: "invite" })}>
            Scan or paste its code
          </button>
        </div>
      </div>

      <div className="setting">
        <div className="field">
          <span>Join another device</span>
          <div className="setting-note">
            This device takes the other's ledger, settings and chats.
            {status?.hasData && " What is on this device now is replaced, after a complete copy of it is saved."}
          </div>
        </div>
        <div className="row">
          <button
            className="btn small"
            onClick={() => (status?.hasData ? setMode({ kind: "consentToShow" }) : void show("join"))}
          >
            Show a code
          </button>
          <button className="btn small ghost" onClick={() => setMode({ kind: "scan", role: "join" })}>
            Scan or paste its code
          </button>
        </div>
        {mode.kind === "consentToShow" && (
          <div className="callout warn small" role="alertdialog" aria-label="Replace this device's data">
            <span>
              When the other device scans the code, this device's ledger, settings and chats are replaced by the other's. A
              complete copy of them is saved first.
            </span>
            <div className="row">
              <button className="btn small danger" onClick={() => void show("join")}>
                Show the code
              </button>
              <button className="btn small ghost" onClick={() => setMode({ kind: "idle" })} autoFocus>
                Cancel
              </button>
            </div>
          </div>
        )}
      </div>

      {shown && left > 0 && (
        <div className="setting sync-code">
          <div className="field">
            <span>{shown.role === "invite" ? "Scan this on the device to add" : "Scan this on the device to join"}</span>
          </div>
          <img
            className="sync-qr"
            alt="Pairing code"
            src={`data:image/svg+xml;utf8,${encodeURIComponent(shown.svg)}`}
          />
          <div className="small muted">
            Or paste it there:{" "}
            <button className="btn small ghost" onClick={() => void navigator.clipboard?.writeText(shown.text)}>
              Copy the code
            </button>
          </div>
          <div className="small muted">
            Works for one device, for {Math.floor(left / 60)}:{String(left % 60).padStart(2, "0")} more.
          </div>
          <button className="btn small ghost" onClick={() => void api.cancelCode().then(load)}>
            Stop showing it
          </button>
        </div>
      )}

      {mode.kind === "scan" && (
        <div className="setting sync-code">
          <Scanner onCode={onScanned} />
          <label className="field">
            <span>Or paste the code</span>
            <textarea className="mono" rows={3} value={paste} onChange={(e) => setPaste(e.target.value)} />
          </label>
          <div className="row">
            <button className="btn small" disabled={!paste.trim()} onClick={() => void read(paste, mode.role)}>
              Use the code
            </button>
            <button className="btn small ghost" onClick={() => setMode({ kind: "idle" })}>
              Cancel
            </button>
          </div>
        </div>
      )}

      {mode.kind === "confirm" && (
        <div className="callout warn small" role="alertdialog" aria-label="Replace this device's data">
          <span>
            Join {mode.preview.name}? This device's ledger, settings and chats are replaced by {mode.preview.name}'s. A
            complete copy of them is saved first.
          </span>
          <div className="row">
            <button className="btn small danger" onClick={() => void submit(mode.text)}>
              Join
            </button>
            <button className="btn small ghost" onClick={() => setMode({ kind: "idle" })} autoFocus>
              Cancel
            </button>
          </div>
        </div>
      )}

      <div className="setting">
        <div className="field">
          <span>Connection</span>
          <div className="setting-note">See whether the devices can reach each other, and what stands in the way.</div>
        </div>
        <div className="row">
          <button className="btn small" disabled={checking} onClick={() => void runCheck()}>
            {checking ? "Checking…" : "Check the connection"}
          </button>
        </div>
        {check && <CheckReport check={check} />}
      </div>
      {error && <div className="small neg">{error}</div>}
    </section>
  );
}

/** The connection check's findings. */
// Spec: tandem.SYN-23, tandem.SYN-28, tandem.SYN-29
function CheckReport({ check }: { check: SyncCheck }) {
  return (
    <div className="sync-check small">
      <div>
        <strong>This device's addresses:</strong> {check.addresses.length ? check.addresses.join(", ") : "none"}
      </div>
      <div>
        <strong>Sync listens:</strong> {check.port != null ? `yes, on port ${check.port}` : `no${check.listenError ? ` (${check.listenError})` : ""}`}
      </div>
      <div>
        <strong>Answered the search:</strong> {check.answering.length ? check.answering.join(", ") : "no device"}
      </div>
      {check.devices.length > 0 && (
        <ul className="sync-devices">
          {check.devices.map((d) => (
            <li key={`${d.kind}-${d.name}`}>
              <div>
                <strong>{d.name}</strong>
                {d.kind === "lastCode" && <span className="muted"> · whose code was used last</span>}:{" "}
                {d.reached ? <span className="pos">reached</span> : <span className="neg">not reached</span>}
                {d.answeredSearch ? "" : " · didn't answer the search"}
              </div>
              <div className="muted">
                {d.addresses.length ? d.addresses.join(", ") : "No address known"} · Synced: {when(d.lastSynced)} · Last
                reached this device: {when(d.lastReachedUs)}
              </div>
            </li>
          ))}
        </ul>
      )}
      {check.problems.map((p) => (
        <ProblemNote key={p.explained.reason} explained={p.explained} devices={p.devices} />
      ))}
      {check.problems.length === 0 && <div className="pos">Nothing stands in the way.</div>}
    </div>
  );
}
