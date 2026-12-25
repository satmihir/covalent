import assert from "node:assert/strict";
import test from "node:test";
import { ApiError } from "./api.ts";
import { endsIncognito, INCOGNITO_PATH, incognitoGone } from "./incognito.ts";
import { route } from "./work/navigate.ts";

test("spoken requests to end incognito are recognized, and nothing longer is", () => {
  for (const said of ["End incognito", "end incognito.", "Exit incognito mode!", "please leave incognito", "Stop incognito chat please", "close incognito"]) {
    assert.equal(endsIncognito(said), true, said);
  }
  for (const said of ["incognito", "end", "end the incognito chat about bread", "how do I end incognito", "end incognito and tell me a joke", "start incognito"]) {
    assert.equal(endsIncognito(said), false, said);
  }
});

test("only a missing or ended chat counts as an ended incognito chat", () => {
  assert.equal(incognitoGone(new ApiError("incognito_ended", "ended", 410)), true);
  assert.equal(incognitoGone(new ApiError("not_found", "no such chat", 404)), true);
  assert.equal(incognitoGone(new ApiError("incognito_unsupported", "no", 403)), false);
  assert.equal(incognitoGone(new ApiError("busy", "wait", 409)), false);
  assert.equal(incognitoGone(new Error("network")), false);
});

test("the incognito view is a chat page whose address carries no chat ID", () => {
  assert.deepEqual(route(INCOGNITO_PATH), { page: "chat" });
  assert.equal(/[0-9a-f]{16}/.test(INCOGNITO_PATH), false);
});
