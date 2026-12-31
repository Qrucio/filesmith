interface MimeHandler {
  getStreamInfo(): Promise<{ streamUrl: string; originalUrl: string }>;
  abortAndFallbackToNativeHandler(): Promise<void>;
}

declare const chrome: { mimeHandler?: MimeHandler };
declare const browser: {
  tabs: { getCurrent(): Promise<{ id: number }> };
  storage: { session: { get(key: string): Promise<Record<string, { id: string; url: string }>> } };
};

export const handler = location.protocol === "chrome-extension:" ? chrome.mimeHandler : undefined;

async function source() {
  if (handler) return handler.getStreamInfo();
  if (location.protocol !== "moz-extension:") throw new Error("Open a PDF from your device.");
  const key = String((await browser.tabs.getCurrent()).id);
  const entry = (await browser.storage.session.get(key))[key];
  if (!entry || location.hash !== "#" + entry.id) throw new Error("This link expired. Reopen the original PDF.");
  return { streamUrl: entry.url, originalUrl: entry.url };
}

export async function incomingPdf(signal: AbortSignal) {
  const { streamUrl, originalUrl } = await source();
  signal.throwIfAborted();
  const response = await fetch(streamUrl, { signal, credentials: "include" });
  if (!response.ok || (!handler && !/^application\/pdf\b/i.test(response.headers.get("content-type") ?? ""))) {
    throw new Error("Couldn’t retrieve this PDF. Try opening a downloaded copy.");
  }
  const blob = await response.blob();
  let name = new URL(originalUrl).pathname.split("/").pop() || "Document";
  try {
    name = decodeURIComponent(name);
  } catch {
    // Keep malformed URL escapes as literal text.
  }
  return new File([blob], /\.pdf$/i.test(name) ? name : name + ".pdf", { type: "application/pdf" });
}
