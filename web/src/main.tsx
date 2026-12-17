import { Buffer } from "buffer";
import { StrictMode } from "react";
import { createRoot } from "react-dom/client";
import { App } from "./App";
import { loadConfig } from "./lib/config";
import "./index.css";

// @solana/web3.js 1.x expects a global Buffer in the browser.
(globalThis as { Buffer?: typeof Buffer }).Buffer ??= Buffer;

const root = document.getElementById("root");
if (!root) throw new Error("missing #root");

void loadConfig().then((config) =>
  createRoot(root).render(
    <StrictMode>
      <App config={config} />
    </StrictMode>,
  ),
);
