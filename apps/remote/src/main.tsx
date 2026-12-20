import { StrictMode } from "react";
import { createRoot } from "react-dom/client";
import { App } from "./App";
import { followSystemTheme } from "./lib/appearance";
import { installBackgroundTracker } from "./lib/backgroundWork";
import { boot } from "./lib/controller";
import { trackKeyboard, trackVisibility } from "./lib/viewport";
import "./styles.css";

if ("scrollRestoration" in history) history.scrollRestoration = "manual";

followSystemTheme();
trackKeyboard();
trackVisibility();
installBackgroundTracker();
void boot();

createRoot(document.getElementById("root")!).render(
  <StrictMode>
    <App />
  </StrictMode>,
);
