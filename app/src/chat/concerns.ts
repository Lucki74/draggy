import type { Concern } from "../agent/smart";

/** Why smart approvals asked about a command. */
export const CONCERN_KEY: Record<Concern, string> = {
  deletesOutside: "riskDeletesOutside",
  networkWrite: "riskNetworkWrite",
  credentialPath: "riskCredentialPath",
  packageInstall: "riskPackageInstall",
  diskTool: "riskDiskTool",
  systemTool: "riskSystemTool",
  model: "riskFlagged",
  unrated: "riskUnrated",
};
