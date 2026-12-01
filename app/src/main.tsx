// SPDX-License-Identifier: AGPL-3.0-or-later
import React from "react";
import ReactDOM from "react-dom/client";
import App from "./App";
import ErrorBoundary from "./ErrorBoundary";
import "./styles.css";
import { applyTheme, storedTheme } from "./theme";

applyTheme(storedTheme(), false);

ReactDOM.createRoot(document.getElementById("root") as HTMLElement).render(
  <React.StrictMode>
    <ErrorBoundary what="ZipFlight">
      <App />
    </ErrorBoundary>
  </React.StrictMode>,
);
