// Holds the constants in the code to the named values in `.spec/`: the spec is
// where they are decided, and a constant that drifts from it fails here. Change
// the spec first, then the constant.
import { describe, expect, test } from "bun:test";
import { readdirSync, readFileSync, statSync } from "node:fs";
import { join } from "node:path";
import { z } from "zod";
import { parseJson } from "../src/lib/schemas";

const ROOT = join(import.meta.dir, "..");
const read = (path: string) => readFileSync(join(ROOT, path), "utf8");

const SpecValueSchema = z.object({ id: z.string(), value: z.unknown(), dark: z.string().optional() });
type SpecValue = z.infer<typeof SpecValueSchema>;
const SpecItemSchema = z.object({ values: z.array(SpecValueSchema).optional() });

function specFiles(dir: string): string[] {
  return readdirSync(dir).flatMap((name) => {
    const path = join(dir, name);
    if (statSync(path).isDirectory()) return specFiles(path);
    return path.endsWith(".json") ? [path] : [];
  });
}

const values = new Map<string, SpecValue>();
for (const path of specFiles(join(ROOT, ".spec"))) {
  const item = SpecItemSchema.parse(parseJson(readFileSync(path, "utf8")));
  for (const v of item.values ?? []) values.set(v.id, v);
}

function value(id: string): SpecValue {
  const v = values.get(id);
  if (!v) throw new Error(`The spec has no value ${id}`);
  return v;
}

const numberValue = (id: string) => z.number().parse(value(id).value);

/** The CSS custom properties in a block of styles.css, lowercased. */
function cssTokens(block: string): Map<string, string> {
  return new Map([...block.matchAll(/--([a-z-]+):\s*([^;]+);/g)].map((m) => [m[1] ?? "", (m[2] ?? "").trim().toLowerCase()]));
}

/** A Rust or Lean integer literal after `name`, ignoring `_` separators. */
function intConst(source: string, pattern: RegExp): number {
  const m = source.match(pattern);
  if (!m?.[1]) throw new Error(`No match for ${pattern}`);
  return Number(m[1].replaceAll("_", ""));
}

// Spec: ENG-10
describe("constants follow the spec's named values", () => {
  // Spec: BRD-2
  test("theme colours", () => {
    const css = read("src/styles.css");
    const light = cssTokens(css.slice(0, css.indexOf("@media (prefers-color-scheme: dark)")));
    const darkStart = css.indexOf("@media (prefers-color-scheme: dark)");
    const dark = cssTokens(css.slice(darkStart, css.indexOf("\n}\n", darkStart)));
    const pairs: [string, string][] = [
      ["color.paper", "bg"],
      ["color.navy", "navy"],
      ["color.gold", "gold"],
      ["color.mint", "mint"],
      ["color.kapital", "kapital"],
      ["color.dividend", "dividend"],
      ["color.warning", "warning"],
    ];
    for (const [id, token] of pairs) {
      const v = value(id);
      expect({ id, light: light.get(token) }).toEqual({ id, light: String(v.value).toLowerCase() });
      if (v.dark) expect({ id, dark: dark.get(token) }).toEqual({ id, dark: v.dark.toLowerCase() });
    }
  });

  // Spec: BRD-1
  test("the logo's line runs from gold to mint", () => {
    for (const path of ["design/logo.svg", "src/components/Logo.tsx"]) {
      const svg = read(path).toLowerCase();
      expect({ path, gold: svg.includes(String(value("color.gold").dark).toLowerCase()) }).toEqual({ path, gold: true });
      expect({ path, mint: svg.includes(String(value("color.mint").dark).toLowerCase()) }).toEqual({ path, mint: true });
    }
  });

  // Spec: ACC-1
  test("account types", () => {
    const api = read("src/api.ts");
    const block = api.slice(api.indexOf("DEPOT_KIND_LABEL"), api.indexOf("};", api.indexOf("DEPOT_KIND_LABEL")));
    const labels = [...block.matchAll(/:\s*"([^"]+)"/g)].map((m) => m[1]);
    expect(labels).toEqual(z.array(z.string()).parse(value("account.types").value));
  });

  // Spec: MOD-1
  test("quantity scale in the Lean model and its Rust port", () => {
    const scale = numberValue("model.qty-scale");
    expect(intConst(read("src-tauri/src/model.rs"), /pub const QTY_SCALE: i128 = ([\d_]+);/)).toBe(scale);
    expect(intConst(read("lean/Wallstreet/Model.lean"), /def qtyScale : Int := (\d+)/)).toBe(scale);
  });

  // Spec: ENG-4
  test("conformance cases", () => {
    const cases = intConst(read("src-tauri/tests/lean_conformance.rs"), /const DEFAULT_CASES: u64 = ([\d_]+);/);
    expect(cases).toBe(numberValue("conformance.cases"));
  });

  // Spec: PRC-12
  test("Yahoo retry policy", () => {
    const yahoo = read("src-tauri/src/yahoo.rs");
    expect(intConst(yahoo, /pub const RETRIES: u64 = (\d+);/)).toBe(numberValue("prices.retries"));
    const pause = String(value("prices.retry-pause").value);
    expect(`${intConst(yahoo, /pub const RETRY_PAUSE_MS: u64 = ([\d_]+);/)}ms`).toBe(pause);
  });

  // Spec: STM-8
  test("the default models that read statements", () => {
    const openrouter = read("src-tauri/src/settings.rs").match(/pub const OPENROUTER_DEFAULT_MODEL: &str = "([^"]+)";/);
    expect(openrouter?.[1]).toBe(String(value("statements.model").value));
    const anthropic = read("src-tauri/src/claude.rs").match(/pub const DEFAULT_MODEL: &str = "([^"]+)";/);
    expect(anthropic?.[1]).toBe(String(value("statements.anthropic-model").value));
  });

  // Spec: DEV-1, DEV-4
  test("development identity", () => {
    const suffix = String(value("dev.identifier-suffix").value);
    const Conf = z.object({ identifier: z.string() });
    const prod = Conf.extend({
      bundle: z.object({ android: z.object({ debugApplicationIdSuffix: z.string() }) }),
    }).parse(parseJson(read("src-tauri/tauri.conf.json")));
    const dev = Conf.parse(parseJson(read("src-tauri/tauri.dev.conf.json")));
    expect(dev.identifier).toBe(`${prod.identifier}${suffix}`);
    expect(prod.bundle.android.debugApplicationIdSuffix).toBe(suffix);
  });

  // Spec: counsel.AGT-3, counsel.DAT-3
  test("the analyst's limits", () => {
    const analyst = read("src-tauri/src/analyst.rs");
    expect(intConst(analyst, /pub const MAX_STEPS: usize = (\d+);/)).toBe(numberValue("counsel.max-steps"));
    expect(intConst(analyst, /pub const QUERY_ROWS: usize = (\d+);/)).toBe(numberValue("counsel.query-rows"));
    const timeout = String(value("counsel.query-timeout").value).match(/^(\d+)s$/);
    if (!timeout?.[1]) throw new Error("counsel.query-timeout is not a number of seconds");
    expect(intConst(analyst, /pub const QUERY_TIMEOUT_MS: u64 = ([\d_]+);/)).toBe(Number(timeout[1]) * 1000);
  });

  // Spec: tandem.SYN-9, tandem.SYN-18
  test("pairing codes and snapshots", () => {
    const seconds = (id: string) => {
      const m = String(value(id).value).match(/^(\d+)(min|d)$/);
      if (!m?.[1]) throw new Error(`${id} is not minutes or days`);
      return Number(m[1]) * (m[2] === "min" ? 60 : 24 * 60 * 60);
    };
    const pairing = read("src-tauri/src/sync/pairing.rs");
    expect(intConst(pairing, /pub const LIFETIME_SECS: i64 = ([\d_]+);/)).toBe(seconds("tandem.pairing-lifetime"));
    const snapshots = read("src-tauri/src/sync/snapshots.rs");
    expect(intConst(snapshots, /pub const DAILY_DAYS: i64 = (\d+);/) * 86400).toBe(seconds("tandem.snapshot-daily"));
    expect(intConst(snapshots, /pub const WEEKLY_DAYS: i64 = (\d+);/) * 86400).toBe(seconds("tandem.snapshot-weekly"));
  });

  // Spec: DGN-1
  test("diagnostics entries kept", () => {
    const keep = intConst(read("src-tauri/src/diagnostics.rs"), /pub const KEEP: usize = (\d+);/);
    expect(keep).toBe(numberValue("diagnostics.keep"));
  });

  // Spec: keel.ENG-3
  test("packages wait the minimum release age", () => {
    const age = String(value("keel.deps-minimum-age").value).match(/^(\d+)d$/);
    if (!age?.[1]) throw new Error("keel.deps-minimum-age is not a number of days");
    const seconds = intConst(read("bunfig.toml"), /^minimumReleaseAge = (\d+)$/m);
    expect(seconds).toBe(Number(age[1]) * 24 * 60 * 60);
  });
});
