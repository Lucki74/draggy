/** A script for a page in a frame, as text: scripts/pageScriptPlugin.ts bundles it. */
declare module "*?page" {
  const text: string;
  export default text;
}
