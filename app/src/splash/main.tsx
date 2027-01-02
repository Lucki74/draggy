import { StrictMode } from "react";
import { createRoot } from "react-dom/client";
import "@fontsource-variable/geologica/full.css";
import "../index.css";
import { paintAppearance } from "../app/themePacks";
import { colorTheme } from "../app/themes";
import type { FixedTheme } from "../types";
import SplashScreen from "./SplashScreen";

const boot = window.__DRAGGY_SPLASH__;
const known = (saved: string | null | undefined) => (saved === "light" || saved === "dark" ? saved : colorTheme(saved ?? undefined)?.id as FixedTheme | undefined);
const theme = known(boot?.theme) ?? "system";
paintAppearance({ theme, lightTheme: known(boot?.lightTheme), darkTheme: known(boot?.darkTheme) }, boot?.accent ?? undefined);

createRoot(document.getElementById("root")!).render(
  <StrictMode>
    <SplashScreen language={boot?.language || "en"} />
  </StrictMode>,
);
