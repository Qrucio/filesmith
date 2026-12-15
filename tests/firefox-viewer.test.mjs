import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import test from "node:test";
import { runInNewContext } from "node:vm";

test("Firefox redirects only inline PDF navigations and keeps URLs scoped to the tab", async () => {
  let intercept, close;
  const entries = {};
  const browser = {
    runtime: { getURL: (path) => "moz-extension://test/" + path },
    tabs: { onRemoved: { addListener(fn) { close = fn; } } },
    storage: { session: {
      set(values) { Object.assign(entries, values); },
      remove(key) { delete entries[key]; },
    } },
    webRequest: { onHeadersReceived: { addListener(fn, filter) {
      assert.equal(filter.types.join(), "main_frame");
      intercept = fn;
    } } },
  };
  runInNewContext(readFileSync("extension/firefox.js", "utf8"), { browser, crypto });
  const request = {
    tabId: 8, method: "GET", statusCode: 200, url: "https://example.org/report?private=1",
    responseHeaders: [{ name: "Content-Type", value: "Application/PDF; charset=binary" }],
  };
  for (const change of [
    { method: "POST" }, { statusCode: 404 }, { tabId: -1 }, { responseHeaders: [] },
    { responseHeaders: [{ name: "content-type", value: "application/pdf-other" }] },
    { responseHeaders: [...request.responseHeaders, { name: "Content-Disposition", value: "Attachment; filename=a.pdf" }] },
  ]) {
    assert.equal(await intercept({ ...request, ...change }), undefined);
  }
  assert.deepEqual(entries, {});
  const { redirectUrl } = await intercept(request);
  assert.equal(redirectUrl, "moz-extension://test/viewer.html#" + entries[8].id);
  assert.equal(entries[8].url, request.url);
  close(8);
  assert.deepEqual(entries, {});
});
