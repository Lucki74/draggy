import { createContext, type ReactNode } from "react";
import type { ApprovalCardProps } from "./ApprovalCard";

/** Draws the approval card where the desktop one does not fit, such as on a paired phone. */
export const ApprovalCardContext = createContext<((props: ApprovalCardProps) => ReactNode) | null>(null);
