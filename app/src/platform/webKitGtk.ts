/** Whether WebKitGTK draws the app, as it does on Linux. A phone or a browser on Linux has another engine. */
export function onWebKitGtk(agent = typeof navigator === "undefined" ? "" : navigator.userAgent): boolean {
  return /X11/.test(agent) && /AppleWebKit/.test(agent) && !/Chrome/.test(agent);
}
