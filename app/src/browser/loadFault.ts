/** Main's short names for why a page could not be loaded, and the sentence for each. */
const SENTENCES: Record<string, string> = {
  notFound: "browserNotFound",
  refused: "browserRefused",
  offline: "browserOffline",
  timedOut: "browserTimedOut",
  certificate: "browserCertificate",
};

/** Says in one sentence why the page at `url` is not there. */
export function loadFaultText(t: (key: string) => string, fault: string, url: string): string {
  // Without a name and password before the host, which are nobody else's business.
  const site = /^https?:\/\/(?:[^/?#]*@)?([^/?#]+)/i.exec(url)?.[1] ?? url;
  // Without a network no name is found, and a name that is right should not be called wrong.
  const offline = navigator.onLine === false && fault === "notFound";
  const key = offline ? "browserOffline" : (SENTENCES[fault] ?? "browserLoadFailed");
  return t(key).replace("{site}", () => site);
}
