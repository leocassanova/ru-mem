// OpenCode platform-event envelope builders for the V2 shim.
// Shapes mirror upstream normalizeOpenCodeEvent (src/adapters/platform/
// normalize.ts) as consumed by POST /v1/platform/event in the Rust daemon
// (crates/open-mem-core/src/platform.rs). Daemon does validation +
// normalization; these builders only extract fields from V2 hook/event
// payloads into the {eventType, payload, output} envelope. Return null
// when a required field is missing (event is skipped, never sent malformed).
//
// V2 sources (verified against @opencode/plugin promise types):
// - ctx.tool.hook("execute.after")  -> ToolHooks["execute.after"]
//   {tool, sessionID, id: CallID, status, result}
// - ctx.session.hook("prompt")      -> SessionPrompt
//   {sessionID, messageID, prompt: PromptInput.Prompt {text, files?, ...}, delivery}
// - ctx.event.subscribe(...) events -> OpenCodeEvent {type, data:{sessionID,...}}
//   e.g. session.created / session.idle carry data.sessionID.

export interface PlatformEnvelope {
  eventType: string;
  payload: unknown;
  output?: unknown;
}

function asNonEmptyString(v: unknown): string | null {
  return typeof v === "string" && v.trim().length > 0 ? v : null;
}

/** Join text parts: strings and {text} objects, newline-separated, trimmed. */
export function extractTextFromParts(parts: unknown): string {
  if (!Array.isArray(parts)) return "";
  const texts: string[] = [];
  for (const part of parts) {
    if (typeof part === "string") {
      texts.push(part);
    } else if (part && typeof part === "object" && typeof (part as any).text === "string") {
      texts.push((part as any).text);
    }
  }
  return texts.join("\n").trim();
}

/** Legacy tool-result text extraction (execute.after result shapes). */
export function extractText(result: any): string {
  if (result == null) return "";
  if (typeof result === "string") return result;
  if (Array.isArray(result?.content)) {
    return result.content
      .map((c: any) => (typeof c === "string" ? c : c?.text ?? ""))
      .join("\n");
  }
  if (typeof result?.output === "string") return result.output;
  try {
    return JSON.stringify(result);
  } catch {
    return String(result);
  }
}

/**
 * Text of a user prompt admission. V2 PromptInput.Prompt is
 * {text, files?, agents?, skills?}; older/part-based hosts may carry
 * parts[] or content instead — checked in that order.
 */
export function extractPromptText(prompt: any): string {
  if (prompt == null) return "";
  if (typeof prompt === "string") return prompt;
  const direct = asNonEmptyString(prompt.text);
  if (direct) return direct;
  const fromParts = extractTextFromParts(prompt.parts);
  if (fromParts) return fromParts;
  if (typeof prompt.content === "string") return prompt.content;
  const fromContentParts = extractTextFromParts(prompt.content);
  if (fromContentParts) return fromContentParts;
  // {message:{content}} shape defensiveness (chat.message-style payloads)
  if (typeof prompt.message?.content === "string") return prompt.message.content;
  return typeof prompt.text === "string" ? prompt.text : "";
}

/**
 * execute.after hook event -> tool.execute.after envelope.
 * Mem-through tools (mem-*) and events without session/tool are skipped.
 * Result passes through raw when it already carries an `output` string
 * (daemon reads output.output + output.title); otherwise text is extracted.
 */
export function toolExecuteAfterEnvelope(event: any): PlatformEnvelope | null {
  const sessionID = asNonEmptyString(event?.sessionID);
  const tool = asNonEmptyString(event?.tool);
  if (!sessionID || !tool || tool.startsWith("mem-")) return null;
  const result = event.result;
  const output =
    result && typeof result === "object" && typeof result.output === "string"
      ? result
      : { output: extractText(result) };
  return {
    eventType: "tool.execute.after",
    payload: {
      sessionID,
      callID: typeof event?.id === "string" ? event.id : "",
      tool,
    },
    output,
  };
}

/**
 * Session "prompt" hook -> chat.message envelope (user role).
 * Daemon-side persist_chat_message enforces min-length + privacy redaction.
 */
export function promptChatEnvelope(sessionID: unknown, prompt: any): PlatformEnvelope | null {
  const sid = asNonEmptyString(sessionID);
  if (!sid) return null;
  const text = extractPromptText(prompt);
  if (!text.trim()) return null;
  return {
    eventType: "chat.message",
    payload: { sessionID: sid },
    output: { message: { role: "user", content: text } },
  };
}

const SESSION_EVENT_TYPES = new Set([
  "session.created",
  "session.started",
  "session.idle",
  "session.ended",
  "session.completed",
]);

/**
 * Subscribed OpenCode event -> event envelope. Only lifecycle types the
 * daemon normalizer understands; everything else returns null (skipped).
 */
export function sessionEventEnvelope(event: any): PlatformEnvelope | null {
  const type = asNonEmptyString(event?.type);
  if (!type || !SESSION_EVENT_TYPES.has(type)) return null;
  const sessionID =
    asNonEmptyString(event?.data?.sessionID) ??
    asNonEmptyString(event?.properties?.sessionID) ??
    asNonEmptyString(event?.sessionID);
  if (!sessionID) return null;
  return {
    eventType: "event",
    payload: { event: { type, properties: { sessionID } } },
  };
}
