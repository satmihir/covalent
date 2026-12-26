import assert from "node:assert/strict";
import test from "node:test";
import { keyBytes, sameKey, restoreSubscription, unsupportedMessage } from "./push.ts";

test("the VAPID key is decoded and compared byte for byte", () => {
  const bytes = keyBytes("BP_-AA");
  assert.deepEqual([...bytes], [4, 255, 254, 0]);
  assert.equal(sameKey(bytes.buffer, bytes), true);
  assert.equal(sameKey(new Uint8Array([4, 255]).buffer, bytes), false);
  assert.equal(sameKey(null, bytes), false);
});

test("unsupported explanations distinguish native, insecure and other browsers", () => {
  assert.match(unsupportedMessage(true, "", false), /current one from Xcode/);
  assert.match(unsupportedMessage(false, "iPhone", true), /Safari.*Home Screen/);
  assert.match(unsupportedMessage(false, "Desktop", false), /HTTPS/);
  assert.match(unsupportedMessage(false, "Desktop", true), /Safari.*Home Screen/);
});

test("restoring subscriptions posts the existing one or replaces a different key", async () => {
  const original = globalThis.fetch;
  const requests: unknown[] = [];
  globalThis.fetch = async (_input, init) => {
    requests.push(JSON.parse(String(init?.body)));
    return new Response("{}", { status: 200 });
  };
  try {
    let removed = 0, made = 0;
    const existing = {
      options: { applicationServerKey: keyBytes("AQID").buffer },
      toJSON: () => ({ endpoint: "https://example.test/old" }),
      unsubscribe: async () => { removed++; return true; },
    };
    const manager = {
      getSubscription: async () => existing,
      subscribe: async (options: PushSubscriptionOptionsInit) => {
        made++;
        assert.deepEqual([...(options.applicationServerKey as Uint8Array)], [4, 5, 6]);
        return { toJSON: () => ({ endpoint: "https://example.test/new" }) };
      },
    };
    const registration = { pushManager: manager } as unknown as ServiceWorkerRegistration;
    assert.equal(await restoreSubscription(undefined, "AQID"), false);
    assert.equal(await restoreSubscription(registration, "AQID"), true);
    assert.equal(removed, 0); assert.equal(made, 0);
    assert.equal(await restoreSubscription(registration, "BAUG"), true);
    assert.equal(removed, 1); assert.equal(made, 1);
    assert.deepEqual(requests, [{ endpoint: "https://example.test/old" }, { endpoint: "https://example.test/new" }]);
  } finally { globalThis.fetch = original; }
});
