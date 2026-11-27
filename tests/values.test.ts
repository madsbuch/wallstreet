// Holds the constants in the code to the named values in `.spec/`: the spec is
// where they are decided, and a constant that drifts from it fails here. Change
// the spec first, then the constant.
import { describe, expect, test } from "bun:test";
import { readdirSync, readFileSync, statSync } from "node:fs";
import { join } from "node:path";

const ROOT = join(import.meta.dir, "..");
const read = (path: string) => readFileSync(join(ROOT, path), "utf8");

type SpecValue = { id: string; value: unknown; dark?: string };

function specFiles(dir: string): string[] {
  return readdirSync(dir).flatMap((name) => {
    const path = join(dir, name);
    if (statSync(path).isDirectory()) return specFiles(path);
    return path.endsWith(".json") ? [path] : [];
  });
}

const values = new Map<string, SpecValue>();
for (const path of specFiles(join(ROOT, ".spec"))) {
  const item = JSON.parse(readFileSync(path, "utf8")) as { values?: SpecValue[] };
  for (const v of item.values ?? []) values.set(v.id, v);
}

function value(id: string): SpecValue {
  const v = values.get(id);
  if (!v) throw new Error(`The spec has no value ${id}`);
  return v;
}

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
    expect(labels).toEqual(value("account.types").value as string[]);
  });

  // Spec: MOD-1
  test("quantity scale in the Lean model and its Rust port", () => {
    const scale = value("model.qty-scale").value;
    expect(intConst(read("src-tauri/src/model.rs"), /pub const QTY_SCALE: i128 = ([\d_]+);/)).toBe(scale as number);
    expect(intConst(read("lean/Wallstreet/Model.lean"), /def qtyScale : Int := (\d+)/)).toBe(scale as number);
  });

  // Spec: ENG-4
  test("conformance cases", () => {
    const cases = intConst(read("src-tauri/tests/lean_conformance.rs"), /const DEFAULT_CASES: u64 = ([\d_]+);/);
    expect(cases).toBe(value("conformance.cases").value as number);
  });

  // Spec: PRC-12
  test("Yahoo retry policy", () => {
    const yahoo = read("src-tauri/src/yahoo.rs");
    expect(intConst(yahoo, /pub const RETRIES: u64 = (\d+);/)).toBe(value("prices.retries").value as number);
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
    const prod = JSON.parse(read("src-tauri/tauri.conf.json"));
    const dev = JSON.parse(read("src-tauri/tauri.dev.conf.json"));
    expect(dev.identifier).toBe(`${prod.identifier}${suffix}`);
    expect(prod.bundle.android.debugApplicationIdSuffix).toBe(suffix);
  });
});
