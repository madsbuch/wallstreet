# Wallstreet: identity

**Wallstreet** gives you a clear view of what is taxed when in your Danish frit
depot. The name nods to finance's most famous street; the identity is calm,
ledger-like and precise rather than flashy or trader-like.

## Logo

![Wallstreet app icon](logo.svg)

`logo.svg` is the master file. The mark is a **W drawn as one rising chart line**
on a navy tile with faint ledger rules, ending in a data-point marker.

- The line fades from **gold** to **mint**: the two tax regimes the app separates
  (realisation → lager).
- The marker at the top right is "where you are now": the latest valuation.
- The faint horizontal rules are ledger paper.

Generated assets:

| Use | File | How |
| --- | --- | --- |
| macOS / Android / Windows icons | `src-tauri/icons/*` | `bun run icons` |
| Favicon | `public/favicon.svg` | tile cropped to its bounds |
| In-app mark | `src/components/Logo.tsx` | inline SVG, keep in sync with `logo.svg` |

Keep clear space of at least ¼ of the tile width around the mark. Don't recolour
the line, rotate the mark, or place it on a busy background.

## Colour

| Token | Light | Dark | Meaning |
| --- | --- | --- | --- |
| Navy | `#13284A` | `#0A1527` (bg) | Brand, primary actions |
| Gold | `#B9861A` | `#E8B84A` | **Realisationsbeskatning** (realised gains; dashed = deferred) |
| Mint | `#18936C` | `#3FCF9F` | **Lagerbeskatning, aktieindkomst** |
| Indigo | `#5A67C8` | `#8E9BF0` | **Lagerbeskatning, kapitalindkomst** |
| Paper | `#F5F3EC` | — | Light background |
| Positive / negative | `#18794E` / `#C03C22` | `#3FCF9F` / `#FF8A70` | Gains / losses |

The regime colours are semantic: anywhere a number belongs to a tax regime, it uses
that regime's colour.

## Type

- **Display** (wordmark, headline figures): system serif. New York on Apple platforms,
  Noto Serif on Android, Georgia as fallback. It gives the "financial paper" feel.
- **UI**: system sans (SF Pro / Roboto).
- **Figures**: always `tabular-nums`, so columns of kroner line up.
- **Codes** (ISIN, depot numbers, dates in the ledger): monospace.

No web fonts are bundled. The app runs fully offline under a strict CSP.

## Voice

English UI, with Danish tax terms kept in Danish where they are the precise legal
concept: *lagerbeskatning*, *realisationsbeskatning*, *aktieindkomst*,
*kapitalindkomst*, *positivliste*. Plain, factual, never promotional. Every number
should say whether it is taxed now or later.
