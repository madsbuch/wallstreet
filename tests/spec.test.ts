// Checks the product spec in `.spec/` against the spec format
// (https://github.com/madsbuch/better-github/blob/main/spec-llms.txt):
// every item fits the schema, every reference resolves, versions carry
// their history, no id is used twice, every part imported from a shared
// spec is the copy it was taken from, and every `Spec: ID` citation in the
// code names a requirement that holds here.
//
// Adapted from madsbuch/commonplace's tests/spec.test.ts.
import { describe, expect, test } from "bun:test";
import { createHash } from "node:crypto";
import { existsSync, readdirSync, readFileSync, statSync } from "node:fs";
import { join, relative } from "node:path";
import { z } from "zod";
import { parseJson } from "../src/lib/schemas";

const ROOT = join(import.meta.dir, "..");
const SPEC = join(ROOT, ".spec");

const Level = z.enum(["must", "should", "may"]);
const Id = z.string().regex(/^[A-Za-z0-9][A-Za-z0-9._-]*$/);
const Day = z.string().regex(/^\d{4}-\d{2}-\d{2}$/);
const Deprecation = z.strictObject({
  reason: z.string().min(1),
  replacedBy: z.array(z.string().min(1)).optional(),
  date: Day.optional(),
});
const Story = z.strictObject({
  id: Id,
  as: z.string().min(1),
  want: z.string().min(1),
  soThat: z.string().min(1).optional(),
  requirements: z.array(z.string().min(1)).optional(),
  related: z.array(z.string().min(1)).optional(),
  deprecation: Deprecation.optional(),
});
const Requirement = z.strictObject({
  id: Id,
  text: z.string().min(1),
  level: Level.optional(),
  version: z.number().int().min(1).optional(),
  history: z
    .array(
      z.strictObject({
        version: z.number().int().min(1),
        text: z.string().min(1),
        level: Level.optional(),
        reason: z.string().min(1),
        date: Day.optional(),
      }),
    )
    .optional(),
  related: z.array(z.string().min(1)).optional(),
  deprecation: Deprecation.optional(),
});
// The value forms are the schema's own patterns, verbatim.
const Hex = z.string().regex(/^#(?:[0-9a-fA-F]{6}|[0-9a-fA-F]{8})$/);
const ValueBase = {
  id: Id,
  description: z.string().optional(),
  related: z.array(z.string().min(1)).optional(),
  deprecation: Deprecation.optional(),
  history: z
    .array(
      z.strictObject({
        value: z.union([z.string(), z.number(), z.array(z.string())]),
        dark: z.string().optional(),
        reason: z.string().min(1),
        date: Day.optional(),
      }),
    )
    .optional(),
};
const Value = z.discriminatedUnion("type", [
  z.strictObject({ ...ValueBase, type: z.literal("color"), value: Hex, dark: Hex.optional() }),
  z.strictObject({
    ...ValueBase,
    type: z.literal("dimension"),
    value: z.string().regex(/^-?\d+(?:\.\d+)?(?:px|rem|em|%|pt|dp|vw|vh)$/),
  }),
  z.strictObject({
    ...ValueBase,
    type: z.literal("duration"),
    value: z.string().regex(/^\d+(?:\.\d+)?(?:ms|s|min|h|d)$/),
  }),
  z.strictObject({ ...ValueBase, type: z.literal("number"), value: z.number(), unit: z.string().min(1).optional() }),
  z.strictObject({ ...ValueBase, type: z.literal("text"), value: z.string() }),
  z.strictObject({ ...ValueBase, type: z.literal("font"), value: z.string().min(1) }),
  z.strictObject({ ...ValueBase, type: z.literal("list"), value: z.array(z.string().min(1)) }),
]);
const Item = z.strictObject({
  $schema: z.string().optional(),
  title: z.string().min(1),
  summary: z.string().optional(),
  deprecation: Deprecation.optional(),
  order: z.number().optional(),
  description: z.string().optional(),
  stories: z.array(Story).optional(),
  requirements: z.array(Requirement).optional(),
  values: z.array(Value).optional(),
  figures: z
    .array(z.strictObject({ src: z.string().min(1).regex(/^[^/]/), alt: z.string().optional(), caption: z.string().optional() }))
    .optional(),
  related: z.array(z.string().min(1)).optional(),
  imports: z
    .array(
      z.strictObject({
        id: z.string().regex(/^[a-z][a-z0-9-]{1,30}$/),
        at: z.string().regex(/^[^/.](?:.*[^/])?$/),
        from: z.string().min(1),
        commit: z.string().regex(/^[0-9a-f]{40}$/),
        tree: z.string().regex(/^[0-9a-f]{40}$/),
        order: z.number().optional(),
        values: z
          .array(
            z.strictObject({
              id: z.string().min(1),
              value: z.union([z.string(), z.number(), z.array(z.string())]),
              dark: z.string().optional(),
              reason: z.string().min(1),
            }),
          )
          .optional(),
        waived: z.array(z.strictObject({ ref: z.string().min(1), reason: z.string().min(1) })).optional(),
      }),
    )
    .optional(),
  shared: z
    .strictObject({ id: z.string().regex(/^[a-z][a-z0-9-]{1,30}$/), logo: z.string().min(1).regex(/^[^/]/).optional() })
    .optional(),
  // Only in a shared part's index.json: what a product must be like before the part is built.
  groundwork: z
    .array(
      z.union([
        z.string().min(1),
        z.strictObject({ text: z.string().min(1), ways: z.array(z.string().min(1)).min(1).optional() }),
      ]),
    )
    .min(1)
    .optional(),
});
type Item = z.infer<typeof Item>;

function walk(dir: string, keep: (path: string) => boolean): string[] {
  if (!existsSync(dir)) return [];
  return readdirSync(dir).flatMap((name) => {
    const path = join(dir, name);
    if (statSync(path).isDirectory()) {
      return name === "node_modules" || name === "target" || name === "gen" || name.startsWith(".")
        ? []
        : walk(path, keep);
    }
    return keep(path) ? [path] : [];
  });
}

/** An item's id: its path in `.spec` without `.json`; a folder's `index.json` is the folder. */
function itemId(path: string): string {
  const rel = relative(SPEC, path).replace(/\.json$/, "");
  return rel === "index" ? "" : rel.replace(/\/index$/, "");
}

const items = new Map<string, Item>();
const problems: string[] = [];
for (const path of walk(SPEC, (p) => p.endsWith(".json"))) {
  let json: unknown;
  try {
    json = parseJson(readFileSync(path, "utf8"));
  } catch (e) {
    problems.push(`${relative(ROOT, path)}: invalid JSON: ${String(e)}`);
    continue;
  }
  const parsed = Item.safeParse(json);
  if (parsed.success) items.set(itemId(path), parsed.data);
  else problems.push(`${relative(ROOT, path)}: ${parsed.error.message}`);
}

const requirementIds = new Set<string>();
const allIds: string[] = [];
for (const item of items.values()) {
  for (const s of item.stories ?? []) allIds.push(s.id);
  for (const r of item.requirements ?? []) {
    allIds.push(r.id);
    requirementIds.add(r.id);
  }
  for (const v of item.values ?? []) allIds.push(v.id);
}
const idSet = new Set(allIds);

/** `#ID`, `#ID@2`, `item`, or `item#ID`. */
function resolves(ref: string): boolean {
  const [item, id] = ref.includes("#") ? ref.split("#", 2) : [ref, undefined];
  if (item !== undefined && item !== "" && !items.has(item)) return false;
  if (id === undefined) return true;
  const bare = id.replace(/@\d+$/, "");
  if (item !== undefined && item !== "") {
    const owner = items.get(item);
    return [...(owner?.stories ?? []), ...(owner?.requirements ?? []), ...(owner?.values ?? [])].some(
      (x) => x.id === bare,
    );
  }
  return idSet.has(bare);
}

/** Git's id for a folder as it is on disk: what `git rev-parse <commit>:<folder>` gives when it's unchanged. */
function gitTree(dir: string): string {
  const entries = readdirSync(dir).map((name) => {
    const path = join(dir, name);
    const stat = statSync(path);
    if (stat.isDirectory()) return { name, sortKey: `${name}/`, mode: "40000", id: gitTree(path) };
    const bytes = readFileSync(path);
    const blob = createHash("sha1").update(`blob ${bytes.length}\0`).update(bytes).digest("hex");
    return { name, sortKey: name, mode: (stat.mode & 0o111) !== 0 ? "100755" : "100644", id: blob };
  });
  // Git orders entries bytewise, a folder as if its name ended in "/".
  entries.sort((a, b) => Buffer.compare(Buffer.from(a.sortKey), Buffer.from(b.sortKey)));
  const body = Buffer.concat(
    entries.flatMap((e) => [Buffer.from(`${e.mode} ${e.name}\0`), Buffer.from(e.id, "hex")]),
  );
  return createHash("sha1").update(`tree ${body.length}\0`).update(body).digest("hex");
}

const imports = items.get("")?.imports ?? [];
/** The items of an imported part: its folder's index and everything under it. */
function partItems(at: string): [string, Item][] {
  return [...items].filter(([id]) => id === at || id.startsWith(`${at}/`));
}

/** Requirements the code may not cite: deprecated ones, those in deprecated items, and those an import waives. */
const notHeld = new Set<string>();
for (const [id, item] of items) {
  for (const r of item.requirements ?? []) {
    const inDeprecated = [...items].some(([other, o]) => o.deprecation && (id === other || id.startsWith(`${other}/`)) && other !== "");
    if (r.deprecation || inDeprecated) notHeld.add(r.id);
  }
}
for (const imp of imports) {
  for (const w of imp.waived ?? []) {
    if (w.ref.startsWith("#")) notHeld.add(w.ref.slice(1).replace(/@\d+$/, ""));
    else for (const [, item] of partItems(w.ref)) for (const r of item.requirements ?? []) notHeld.add(r.id);
  }
}

/** Where code lives, and the files in it that can carry a citation. */
const SOURCES = ["src", "src-tauri/src", "src-tauri/tests", "src-tauri/examples", "lean", "tests", "scripts", ".github"];
const SOURCE_FILE = /\.(ts|tsx|rs|mjs|cjs|lean|css|yml|yaml)$/;
/** `// Spec: A, B` in whatever comment syntax the language has: //, /*, *, #, --. */
const CITATION = /^\s*(?:\/\/|\/\*|\*|#|--)\s*Spec:\s*(.+?)\s*(?:\*\/)?\s*$/gm;

function citations(): { path: string; ref: string }[] {
  const out: { path: string; ref: string }[] = [];
  for (const dir of SOURCES) {
    for (const path of walk(join(ROOT, dir), (p) => SOURCE_FILE.test(p))) {
      for (const m of readFileSync(path, "utf8").matchAll(CITATION)) {
        for (const ref of (m[1] ?? "").split(",").map((s) => s.trim().replace(/@\d+$/, ""))) {
          if (ref) out.push({ path: relative(ROOT, path), ref });
        }
      }
    }
  }
  return out;
}

// Spec: ENG-9
describe("spec", () => {
  test("every item fits the schema", () => {
    expect(problems).toEqual([]);
    expect(items.has("")).toBe(true);
  });

  test("no story, requirement or value id is used twice", () => {
    expect(allIds.filter((id, i) => allIds.indexOf(id) !== i)).toEqual([]);
  });

  test("every reference resolves", () => {
    const bad: string[] = [];
    for (const [id, item] of items) {
      const where = id || "(root)";
      for (const ref of item.related ?? []) if (!resolves(ref)) bad.push(`${where} related ${ref}`);
      for (const s of item.stories ?? []) {
        for (const ref of s.requirements ?? []) {
          if (!ref.startsWith("#") || !requirementIds.has(ref.slice(1).replace(/@\d+$/, ""))) {
            bad.push(`${where} ${s.id} names ${ref}, not a requirement`);
          }
        }
      }
      for (const x of [...(item.stories ?? []), ...(item.requirements ?? []), ...(item.values ?? [])]) {
        for (const ref of x.related ?? []) if (!resolves(ref)) bad.push(`${where} ${x.id} related ${ref}`);
      }
      const deprecations = [
        item.deprecation,
        ...[...(item.stories ?? []), ...(item.requirements ?? []), ...(item.values ?? [])].map((x) => x.deprecation),
      ];
      for (const d of deprecations) {
        for (const ref of d?.replacedBy ?? []) if (!resolves(ref)) bad.push(`${where} replacedBy ${ref}`);
      }
      for (const f of item.figures ?? []) if (!existsSync(join(SPEC, f.src))) bad.push(`${where} figure ${f.src}`);
    }
    expect(bad).toEqual([]);
  });

  test("every value named in backticks exists", () => {
    // Text names a value by its id in backticks; a dotted id that isn't a value is a broken name.
    const bad: string[] = [];
    const valueIds = new Set([...items.values()].flatMap((item) => (item.values ?? []).map((v) => v.id)));
    for (const [id, item] of items) {
      for (const r of item.requirements ?? []) {
        for (const m of r.text.matchAll(/`([a-z][a-z0-9-]*(?:\.[a-z0-9-]+)+)`/g)) {
          if (!valueIds.has(m[1] ?? "")) bad.push(`${id || "(root)"} ${r.id} names \`${m[1]}\``);
        }
      }
    }
    expect(bad).toEqual([]);
  });

  test("versions carry their history", () => {
    const bad: string[] = [];
    for (const [id, item] of items) {
      for (const r of item.requirements ?? []) {
        const versions = (r.history ?? []).map((h) => h.version);
        const expected = Array.from({ length: (r.version ?? 1) - 1 }, (_, i) => i + 1);
        if (JSON.stringify(versions) !== JSON.stringify(expected)) bad.push(`${id || "(root)"} ${r.id} history`);
      }
    }
    expect(bad).toEqual([]);
  });

  test("imports and shared parts are where the root says", () => {
    const bad: string[] = [];
    for (const [id, item] of items) {
      if (id !== "" && item.imports) bad.push(`${id}: imports belong on the root item`);
      if (item.shared && (id === "" || id.includes("/"))) bad.push(`${id || "(root)"}: a shared part is a top-level folder`);
      if (item.shared?.logo !== undefined && !existsSync(join(SPEC, item.shared.logo))) bad.push(`${id} logo ${item.shared.logo}`);
    }
    const ats = imports.map((imp) => imp.at);
    if (new Set(ats).size !== ats.length) bad.push(`a folder is imported twice: ${ats.join(", ")}`);
    for (const imp of imports) {
      const where = `import ${imp.id} at ${imp.at}`;
      if (items.get(imp.at)?.shared?.id !== imp.id) bad.push(`${where}: its index.json isn't the shared part ${imp.id}`);
      const part = partItems(imp.at);
      const ids = part.flatMap(([, item]) => [
        ...(item.stories ?? []),
        ...(item.requirements ?? []),
        ...(item.values ?? []),
      ]);
      for (const x of ids) if (!x.id.startsWith(`${imp.id}.`)) bad.push(`${where}: ${x.id} lacks the part's prefix`);
      const valueIds = new Set(part.flatMap(([, item]) => (item.values ?? []).map((v) => v.id)));
      for (const v of imp.values ?? []) if (!valueIds.has(v.id)) bad.push(`${where}: values ${v.id} isn't one of its values`);
      const partIds = new Set(ids.filter((x) => !("type" in x)).map((x) => x.id));
      for (const w of imp.waived ?? []) {
        const ok = w.ref.startsWith("#")
          ? partIds.has(w.ref.slice(1).replace(/@\d+$/, ""))
          : partItems(w.ref).length > 0 && (w.ref === imp.at || w.ref.startsWith(`${imp.at}/`));
        if (!ok) bad.push(`${where}: waived ${w.ref} isn't a requirement, story or item of it`);
      }
    }
    // A shared part's ids are its own: the product's entries never take its prefix.
    for (const [id, item] of items) {
      if (imports.some((imp) => id === imp.at || id.startsWith(`${imp.at}/`))) continue;
      for (const x of [...(item.stories ?? []), ...(item.requirements ?? []), ...(item.values ?? [])]) {
        const prefixed = imports.find((imp) => x.id.startsWith(`${imp.id}.`));
        if (prefixed) bad.push(`${id || "(root)"} ${x.id} uses the prefix of the shared part ${prefixed.id}`);
      }
    }
    expect(bad).toEqual([]);
  });

  test("every imported part is the copy it was taken from", () => {
    const changed = imports
      .filter((imp) => !existsSync(join(SPEC, imp.at)) || gitTree(join(SPEC, imp.at)) !== imp.tree)
      .map((imp) => `${imp.at} differs from ${imp.from} at ${imp.commit}: change it there and import it again`);
    expect(changed).toEqual([]);
  });

  test("code cites only requirements that hold here", () => {
    const bad: string[] = [];
    for (const { path, ref } of citations()) {
      if (!requirementIds.has(ref)) bad.push(`${path}: ${ref}`);
      else if (notHeld.has(ref)) bad.push(`${path}: ${ref} is deprecated or waived`);
    }
    expect(bad).toEqual([]);
  });
});
