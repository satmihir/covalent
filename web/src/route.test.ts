import test from "node:test";
import assert from "node:assert/strict";
import { lastChat, rememberChat, route } from "./work/navigate.ts";

test("only chat, work and job routes share the document", () => {
  assert.equal(route("/")?.page, "chat");
  assert.equal(route("/c/0123456789abcdef")?.page, "chat");
  assert.equal(route("/work")?.page, "work");
  assert.deepEqual(route("/j/a%20b"), { page: "job", id: "a b" });
  assert.equal(route("/j/%"), null);
  assert.equal(route("/s/0123456789abcdef"), null);
  assert.equal(route("/api/jobs"), null);
});

test("the last chat is not replaced by a work or job path", () => {
  rememberChat("/c/0123456789abcdef");
  rememberChat("/work");
  rememberChat("/j/id");
  assert.equal(lastChat(), "/c/0123456789abcdef");
  rememberChat("/");
  assert.equal(lastChat(), "/");
});
