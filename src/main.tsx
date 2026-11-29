import React from "react";
import ReactDOM from "react-dom/client";
import { Routes } from "@generouted/react-router";
import { ErrorBoundary } from "./components/ErrorBoundary";
import { logUncaught } from "./lib/log";

// Spec: DGN-4
logUncaught();

// A file dropped outside a drop zone must not make the webview navigate to it.
window.addEventListener("dragover", (e) => e.preventDefault());
window.addEventListener("drop", (e) => e.preventDefault());

const root = document.getElementById("root");
if (!root) throw new Error("index.html has no #root element");

// The places and their addresses are the files in src/pages (generouted); src/router.ts types them.
// Spec: UI-7
ReactDOM.createRoot(root).render(
  <React.StrictMode>
    <ErrorBoundary>
      <Routes />
    </ErrorBoundary>
  </React.StrictMode>,
);
