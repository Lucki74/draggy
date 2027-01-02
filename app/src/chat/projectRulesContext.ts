import { createContext } from "react";
import type { ProjectRules } from "../agent/neverAllowed";

/** The permission rules a widget's calls are held to. Without them no widget may call a tool. */
export const ProjectRulesContext = createContext<ProjectRules | null>(null);
