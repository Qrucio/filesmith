// Keep privileged fetch targets out of viewer URLs. Only a real PDF navigation
// can populate this tab's entry, which survives event-page suspension and reload.
browser.webRequest.onHeadersReceived.addListener(
  async ({ tabId, method, statusCode, responseHeaders, url }) => {
    if (tabId < 0 || method !== "GET" || statusCode !== 200) return;
    const header = (name) => responseHeaders.find((h) => h.name.toLowerCase() === name)?.value?.trim();
    if (!/^application\/pdf\s*(;|$)/i.test(header("content-type"))) return;
    if (/^attachment\b/i.test(header("content-disposition"))) return;
    const id = crypto.randomUUID();
    await browser.storage.session.set({ [tabId]: { id, url } });
    return { redirectUrl: browser.runtime.getURL("viewer.html#" + id) };
  },
  { urls: ["http://*/*", "https://*/*"], types: ["main_frame"] },
  ["blocking", "responseHeaders"],
);
browser.tabs.onRemoved.addListener((id) => browser.storage.session.remove(String(id)));
