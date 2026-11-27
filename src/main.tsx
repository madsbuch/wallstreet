import React from "react";
import ReactDOM from "react-dom/client";
import App from "./App";

// A file dropped outside a drop zone must not make the webview navigate to it.
window.addEventListener("dragover", (e) => e.preventDefault());
window.addEventListener("drop", (e) => e.preventDefault());

ReactDOM.createRoot(document.getElementById("root") as HTMLElement).render(
  <React.StrictMode>
    <App />
  </React.StrictMode>,
);
