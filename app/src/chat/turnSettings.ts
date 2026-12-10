import { createContext } from "react";
import type { AppSettings } from "../types";

/** The settings a reply is drawn with, so a child's own view inside it reads the same. */
export const TurnSettingsContext = createContext<AppSettings | null>(null);

/** Opens a child's conversation from the reply, which stays mounted when the finished turn folds its steps away. */
export const OpenSubagentContext = createContext<((stepId: string) => void) | null>(null);
