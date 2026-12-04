/** N for a `3.0.N` version, 0 for a build from source, null for any other version. */
export function buildNumber(version: string | null | undefined): number | null {
  const match = /^3\.0\.(\d+)$/.exec(version ?? "");
  return match ? Number(match[1]) : null;
}

/** `3.0.N` is build N, `3.0.0` is a build from source, anything else keeps its version. */
export function buildLabel(version: string | null | undefined, t: (key: string) => string): string {
  if (!version) return "";
  const number = buildNumber(version);
  if (number === null) return `v${version}`;
  return number > 0 ? t("buildNumber").replace("{n}", String(number)) : t("devBuild");
}

/** `v3.0.5 (build 5)`: the version with its build in brackets; other versions keep the plain form. */
export function versionLabel(version: string | null | undefined, t: (key: string) => string): string {
  if (!version) return "";
  if (!/^3\.0\.\d+$/.test(version)) return `v${version}`;
  return t("versionWithBuild").replace("{version}", version).replace("{build}", buildLabel(version, t));
}
