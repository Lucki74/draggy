import { createContext } from "react";

/** Whether Enter sends an edited message. The page on a paired phone turns it off where its message box starts a new line. */
export const EnterSendsContext = createContext(true);
