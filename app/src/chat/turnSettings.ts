import { createContext } from "react";
import type { AppSettings } from "../types";

/** The settings a reply is drawn with, so a child's own view inside it reads the same. */
export const TurnSettingsContext = createContext<AppSettings | null>(null);
