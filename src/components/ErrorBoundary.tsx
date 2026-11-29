import { Component, type ErrorInfo, type ReactNode } from "react";
import { logError } from "../lib/log";

/**
 * Catches an error while drawing a screen: it goes in the diagnostics log, and
 * the screen says so and offers to try again, instead of the app going blank.
 */
// Spec: DGN-6
export class ErrorBoundary extends Component<{ children: ReactNode }, { failed: string | null }> {
  state: { failed: string | null } = { failed: null };

  static getDerivedStateFromError(error: unknown) {
    return { failed: error instanceof Error ? error.message : String(error) };
  }

  componentDidCatch(error: unknown, info: ErrorInfo) {
    const where =
      info.componentStack
        ?.split("\n")
        .find((line) => line.trim())
        ?.trim() ?? "";
    logError("screen", `${error instanceof Error ? error.message : String(error)}${where ? ` (${where})` : ""}`);
  }

  render() {
    if (this.state.failed === null) return this.props.children;
    return (
      <div className="error-screen">
        <h1>Something went wrong</h1>
        <div className="callout error">{this.state.failed}</div>
        <p className="muted">It is in the log under Settings → Diagnostics. Try again, or restart the app.</p>
        <button className="btn" onClick={() => this.setState({ failed: null })}>
          Try again
        </button>
      </div>
    );
  }
}
