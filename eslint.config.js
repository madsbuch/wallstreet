// The type-safety and JSON-boundary rules (the shared part `keel`, see
// .spec/keel). Every Tauri command's answer and every JSON text is parsed
// through a zod schema in src/lib/schemas.ts, so raw `JSON.parse`, `invoke<T>`
// and casts are banned everywhere else. Runs as part of `bun run build` (and so
// in CI) and alone as `bun run lint`.
//
// Spec: keel.ENG-2
//
// Deliberately minimal: a lint failure always means one of these rules was
// broken, never style noise.
import tseslint from "typescript-eslint";
import reactHooks from "eslint-plugin-react-hooks";
import eslintComments from "@eslint-community/eslint-plugin-eslint-comments";

const dialogs = ["confirm", "alert", "prompt"];
const dialogMessage = "Native dialogs don't show in the desktop app — use an in-app dialog instead.";

export default tseslint.config(
  { ignores: ["dist/**", "src-tauri/**", "node_modules/**", "lean/**", ".claude/**"] },
  {
    files: ["**/*.{ts,tsx}"],
    extends: [tseslint.configs.base],
    plugins: { "react-hooks": reactHooks, "eslint-comments": eslintComments },
    linterOptions: { reportUnusedDisableDirectives: "error" },
    rules: {
      // None of the rules below may be switched off with a comment — only the
      // hooks dependency check, whose exceptions are judgment calls.
      // Spec: keel.TYP-4
      "eslint-comments/no-restricted-disable": ["error", "*", "!react-hooks", "react-hooks/*", "!react-hooks/exhaustive-deps"],
      "eslint-comments/no-unlimited-disable": "error",
      "react-hooks/rules-of-hooks": "error",
      "react-hooks/exhaustive-deps": "warn",
      // Spec: keel.JSN-1
      "no-restricted-properties": [
        "error",
        {
          object: "JSON",
          property: "parse",
          message: "Raw JSON.parse is banned outside src/lib/schemas.ts — use parseJson and a zod schema there.",
        },
        ...dialogs.map((property) => ({ object: "window", property, message: dialogMessage })),
      ],
      // A type argument or an `as` on what a command hands back claims a shape
      // nobody checked: parse it through src/lib/schemas.ts instead.
      // Spec: keel.JSN-2
      "no-restricted-syntax": [
        "error",
        {
          selector: "CallExpression[callee.name='invoke'][typeArguments]",
          message: "invoke<T>() is an unchecked claim — parse the result with a schema from src/lib/schemas.ts.",
        },
        {
          selector: "TSAsExpression[expression.type='AwaitExpression']",
          message: "Casting an awaited result skips validation — parse it with a schema from src/lib/schemas.ts.",
        },
      ],
      // Spec: keel.TYP-1, keel.TYP-2, keel.TYP-3
      "@typescript-eslint/consistent-type-assertions": ["error", { assertionStyle: "never" }],
      "@typescript-eslint/no-non-null-assertion": "error",
      "@typescript-eslint/no-explicit-any": "error",
      "@typescript-eslint/ban-ts-comment": [
        "error",
        { "ts-expect-error": true, "ts-ignore": true, "ts-nocheck": true, "ts-check": false },
      ],
      "no-restricted-globals": ["error", ...dialogs.map((name) => ({ name, message: dialogMessage }))],
    },
  },
  {
    // The one sanctioned JSON.parse (parseJson) lives here; the dialog bans still apply.
    files: ["src/lib/schemas.ts"],
    rules: {
      "no-restricted-properties": [
        "error",
        ...dialogs.map((property) => ({ object: "window", property, message: dialogMessage })),
      ],
    },
  },
  {
    // generouted writes src/router.ts (the typed addresses) with a blanket
    // `/* eslint-disable */` it doesn't need. Inline config is ignored here, so
    // every rule still applies to the generated code and nothing is disabled.
    // Spec: keel.TYP-4
    files: ["src/router.ts"],
    linterOptions: { noInlineConfig: true, reportUnusedDisableDirectives: "off" },
    rules: { "eslint-comments/no-unlimited-disable": "off", "eslint-comments/no-restricted-disable": "off" },
  },
  {
    files: ["src/**/*.{ts,tsx}"],
    languageOptions: { parserOptions: { projectService: true, tsconfigRootDir: import.meta.dirname } },
    // Spec: keel.TYP-2
    rules: {
      "@typescript-eslint/no-unsafe-assignment": "error",
      "@typescript-eslint/no-unsafe-member-access": "error",
      "@typescript-eslint/no-unsafe-call": "error",
      "@typescript-eslint/no-unsafe-return": "error",
      "@typescript-eslint/no-unsafe-argument": "error",
    },
  },
);
