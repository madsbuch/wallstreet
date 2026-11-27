import { useId } from "react";

/** The Wallstreet mark: a rising "W" chart line on a navy ledger tile.
 * Source of truth: `design/logo.svg`. Keep the two in sync. */
// Spec: BRD-1
export function LogoMark({ size = 36 }: { size?: number }) {
  const id = useId();
  const bg = `${id}-bg`;
  const line = `${id}-line`;
  return (
    <svg width={size} height={size} viewBox="100 100 824 824" aria-hidden="true">
      <defs>
        <linearGradient id={bg} x1="0" y1="0" x2="0" y2="1">
          <stop offset="0" stopColor="#18304F" />
          <stop offset="1" stopColor="#0A1527" />
        </linearGradient>
        <linearGradient id={line} x1="262" y1="0" x2="770" y2="0" gradientUnits="userSpaceOnUse">
          <stop offset="0" stopColor="#E8B84A" />
          <stop offset="0.5" stopColor="#C9D27A" />
          <stop offset="1" stopColor="#3FCF9F" />
        </linearGradient>
      </defs>
      <rect x="100" y="100" width="824" height="824" rx="184" fill={`url(#${bg})`} />
      <polyline
        points="254,378 382,708 512,478 642,708 770,318"
        fill="none"
        stroke={`url(#${line})`}
        strokeWidth="74"
        strokeLinecap="round"
        strokeLinejoin="round"
      />
      <circle cx="770" cy="318" r="58" fill="#3FCF9F" stroke="#13284A" strokeWidth="26" />
      <circle cx="770" cy="318" r="22" fill="#0A1527" />
    </svg>
  );
}

export function Wordmark() {
  return (
    <span className="wordmark">
      <LogoMark size={30} />
      <span className="wordmark-text">Wallstreet</span>
    </span>
  );
}
