// Tests for shim platform-event builders (src/platform-events.ts).
// Run: cd plugin && node --experimental-strip-types --test test/platform-events.test.ts
// (or: npx tsc --noEmit && node ...). No daemon needed — pure builders.
import { test } from "node:test";
import assert from "node:assert/strict";
import {
  toolExecuteAfterEnvelope,
  promptChatEnvelope,
  sessionEventEnvelope,
  extractPromptText,
  extractText,
} from "../src/platform-events.ts";

test("toolExecuteAfterEnvelope builds upstream-normalizable envelope", () => {
  const env = toolExecuteAfterEnvelope({
    sessionID: "ses_1",
    id: "call_1",
    tool: "Read",
    result: { output: "file contents here", title: "Read file" },
  });
  assert.equal(env.eventType, "tool.execute.after");
  assert.deepEqual(env.payload, { sessionID: "ses_1", callID: "call_1", tool: "Read" });
  // output passes through raw (daemon normalize reads output.output / output.title)
  assert.equal((env.output as any).output, "file contents here");
  assert.equal((env.output as any).title, "Read file");
});

test("toolExecuteAfterEnvelope falls back to extracted text when result has no output string", () => {
  const env = toolExecuteAfterEnvelope({
    sessionID: "ses_1",
    id: "call_1",
    tool: "Bash",
    result: { content: [{ type: "text", text: "hello" }, "world"] },
  });
  assert.equal((env.output as any).output, "hello\nworld");
});

test("toolExecuteAfterEnvelope returns null for mem-* tools and missing session", () => {
  assert.equal(toolExecuteAfterEnvelope({ sessionID: "s", id: "c", tool: "mem-find", result: {} }), null);
  assert.equal(toolExecuteAfterEnvelope({ sessionID: "", id: "c", tool: "Read", result: {} }), null);
  assert.equal(toolExecuteAfterEnvelope({ sessionID: "s", id: "c", tool: "", result: {} }), null);
});

test("promptChatEnvelope builds chat.message envelope from PromptInput.Prompt", () => {
  const env = promptChatEnvelope("ses_9", {
    text: "please refactor the auth module",
    files: [{ uri: "file:///a.ts", source: { type: "inline" } }],
  });
  assert.equal(env.eventType, "chat.message");
  assert.deepEqual(env.payload, { sessionID: "ses_9" });
  const msg = (env.output as any).message;
  assert.equal(msg.role, "user");
  assert.equal(msg.content, "please refactor the auth module");
});

test("promptChatEnvelope prefers parts text when prompt.text empty", () => {
  const env = promptChatEnvelope("ses_9", {
    text: "",
    // older/part-based hosts: parts array on the prompt object
    parts: [{ type: "text", text: "part one" }, "part two"],
  } as any);
  assert.equal((env.output as any).message.content, "part one\npart two");
});

test("promptChatEnvelope returns null for empty text and missing session", () => {
  assert.equal(promptChatEnvelope("ses_9", { text: "   " }), null);
  assert.equal(promptChatEnvelope("", { text: "hello there world ok" }), null);
  assert.equal(promptChatEnvelope("ses_9", null as any), null);
});

test("sessionEventEnvelope wraps session.idle / session.created event shapes", () => {
  const idle = sessionEventEnvelope({ type: "session.idle", data: { sessionID: "ses_1" } });
  assert.equal(idle.eventType, "event");
  assert.deepEqual(idle.payload, { event: { type: "session.idle", properties: { sessionID: "ses_1" } } });

  const created = sessionEventEnvelope({ type: "session.created", data: { sessionID: "ses_2", slug: "x" } });
  assert.equal((created.payload as any).event.properties.sessionID, "ses_2");
});

test("sessionEventEnvelope returns null for unknown types and missing sessionID", () => {
  assert.equal(sessionEventEnvelope({ type: "session.reasoning.delta", data: { sessionID: "s" } }), null);
  assert.equal(sessionEventEnvelope({ type: "session.idle", data: {} }), null);
  assert.equal(sessionEventEnvelope({ type: "session.idle" }), null);
  assert.equal(sessionEventEnvelope(null), null);
});

test("extractPromptText handles string, text, parts, content shapes", () => {
  assert.equal(extractPromptText("plain"), "plain");
  assert.equal(extractPromptText({ text: "t" }), "t");
  assert.equal(extractPromptText({ parts: [{ text: "a" }, { type: "text", text: "b" }] }), "a\nb");
  assert.equal(extractPromptText({ content: "c" }), "c");
  assert.equal(extractPromptText(undefined), "");
});

test("extractText handles legacy result shapes", () => {
  assert.equal(extractText("s"), "s");
  assert.equal(extractText({ output: "o" }), "o");
  assert.equal(extractText({ content: [{ text: "x" }, "y"] }), "x\ny");
  assert.equal(extractText(null), "");
});
