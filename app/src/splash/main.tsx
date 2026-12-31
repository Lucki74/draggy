import { StrictMode } from "react";
import { createRoot } from "react-dom/client";
import "@fontsource-variable/geologica/full.css";
import "../index.css";
import { paintAppearance } from "../app/themePacks";
import { colorTheme } from "../app/themes";
import type { AppSettings } from "../types";
import SplashScreen from "./SplashScreen";

const boot = window.__DRAGGY_SPLASH__;
const saved = boot?.theme ?? "";
const theme = (["light", "dark"].includes(saved) || colorTheme(saved) ? saved : "system") as AppSettings["theme"];
paintAppearance(theme, boot?.accent ?? undefined);

createRoot(document.getElementById("root")!).render(
  <StrictMode>
    <SplashScreen language={boot?.language || "en"} />
  </StrictMode>,
);
