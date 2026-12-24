import assert from "node:assert/strict";
import { test } from "node:test";
import { touched } from "./fileView.ts";
import type { Action } from "./api.ts";

test("multi-file edits mark only the files the tool published, even on partial failure", () => {
  const edit: Action = { call_id: "1", tool: "edit_file", target: null, targets: ["./a.txt", "b.txt"], state: "done", operation: null, error: null };
  const failed: Action = { ...edit, call_id: "2", state: "failed", targets: ["b.txt", "c.txt"], error: "failed after one file" };
  const refused: Action = { ...edit, call_id: "3", state: "failed", targets: [], target: "d.txt" };
  assert.deepEqual(touched([edit, failed, refused]), ["a.txt", "b.txt", "c.txt"]);
});
