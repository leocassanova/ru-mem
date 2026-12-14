// open-mem V2 shim: thin TS plugin delegating to Rust daemon (loopback HTTP).
// V2 API verified against https://opencode.ai/docs/build/plugins/server
// - Plugin.define({id, async setup(ctx)})
// - ctx.tool.hook("execute.after", event)  event.status/result/tool
// - ctx.session.hook("prompt", event)      event.sessionID + event.prompt (user admission)
// - ctx.session.hook("context", event)     event.system.push({type:"text",text})
// - ctx.session.hook("compaction", event)  event.result = {summary}
// - ctx.tool.transform(editor)             editor.namespace/add({name,description,input,execute})
// - ctx.event.subscribe({signal})          async iterable
// - ctx.experimental.generate.text({model:{providerID,id},prompt})
// - ctx.location.project.canonical / ctx.location.directory
// Capture ingest goes through POST /v1/platform/event (platform.rs
// normalizer); AI-compression path still posts /v1/compress-with-context.
import { Plugin as PluginMod } from "@opencode/plugin";
import { spawn } from "node:child_process";
import { existsSync } from "node:fs";
import { homedir } from "node:os";
import { join } from "node:path";
import {
  extractText,
  promptChatEnvelope,
  sessionEventEnvelope,
  toolExecuteAfterEnvelope,
} from "./platform-events.ts";

const BASE = process.env.OPEN_MEM_DAEMON_URL || "http://127.0.0.1:3738";

function daemonBinary(): string | null {
  const cands = [
    process.env.OPEN_MEM_BIN,
    "open-mem-daemon",
    join(process.cwd(), "..", "..", "target", "release", "open-mem-daemon"),
    join(process.cwd(), "..", "..", "target", "debug", "open-mem-daemon"),
    join(homedir(), ".local", "bin", "open-mem-daemon"),
    join(homedir(), ".cargo", "bin", "open-mem-daemon"),
  ].filter(Boolean) as string[];
  for (const c of cands) { if (c.includes("/") ? existsSync(c) : false) return c; }
  return "open-mem-daemon";
}
async function ensureDaemon(project: string) {
  try { const r = await fetch(BASE + "/v1/health"); if (r.ok) return; } catch {}
  if (process.env.OPEN_MEM_DAEMON_AUTOSTART === "false") return;
  const bin = daemonBinary(); if (!bin) return;
  try {
    const child = spawn(bin, ["--project", project], { detached: true, stdio: "ignore" });
    child.unref();
  } catch {}
}
async function post(path: string, body: unknown) {
  try { await fetch(BASE + path, { method: "POST", headers: { "content-type": "application/json" }, body: JSON.stringify(body) }); } catch {}
}
async function getContext(mode: string): Promise<string> {
  try {
    const r = await fetch(BASE + "/v1/context?mode=" + encodeURIComponent(mode));
    if (!r.ok) return ""; const j: any = await r.json(); return j.context || "";
  } catch { return ""; }
}
/** Normalized platform-event ingest (daemon validates + dispatches). */
async function postPlatformEvent(envelope: unknown) {
  if (!envelope) return;
  await post("/v1/platform/event", envelope);
}

// Compression prompt — mirrors crates/open-mem-core/src/prompts.rs
// (build_compression_prompt) / src/ai/prompts.ts, so the daemon parser
// (parse_observation_response) accepts the XML verbatim.
function buildCompressionPrompt(toolName: string, toolOutput: string): string {
  return `Compress the following tool output into a structured observation.

Return ONLY an XML block in exactly this format (no markdown fences, no commentary):

<observation>
  <type>decision|bugfix|feature|refactor|discovery|change</type>
  <title>Brief descriptive title (max 80 chars)</title>
  <subtitle>One-line elaboration</subtitle>
  <importance>1-5 (1=trivial/routine, 2=low, 3=normal, 4=significant, 5=critical decision or discovery)</importance>
  <facts>
    <fact>Specific factual detail 1</fact>
    <fact>Specific factual detail 2</fact>
  </facts>
  <narrative>2-3 sentence narrative explaining what happened and why it matters</narrative>
  <concepts>
    <concept>relevant-concept-1</concept>
    <concept>relevant-concept-2</concept>
  </concepts>
  <files_read>
    <file>path/to/file/read</file>
  </files_read>
  <files_modified>
    <file>path/to/file/modified</file>
  </files_modified>
</observation>

Use concepts only from this vocabulary: how-it-works, why-it-exists, what-changed, problem-solution, gotcha, pattern, trade-off.

Tool: ${toolName}

<tool_output>
${toolOutput}
</tool_output>`;
}

const OT = { type: "string", enum: ["decision","bugfix","feature","refactor","discovery","change"] } as const;
const TOOLS: Array<[string,string,any]> = [
  ["mem-find","Search open-mem persistent memory for past tool outputs, decisions, and session context.",{type:"object",properties:{query:{type:"string"},scope:{type:"string",enum:["project","user","all"]},types:{type:"array",items:OT},limit:{type:"integer",minimum:1,maximum:50},cursor:{type:"string"},include:{type:"object",properties:{snippets:{type:"boolean"},scores:{type:"boolean"},relations:{type:"boolean"}}}},required:["query"],additionalProperties:false}],
  ["mem-history","Browse recent sessions and summaries as a timeline.",{type:"object",properties:{limit:{type:"integer",minimum:1,maximum:20},cursor:{type:"string"},sessionId:{type:"string"},anchor:{type:"string"},depthBefore:{type:"integer",minimum:0,maximum:20},depthAfter:{type:"integer",minimum:0,maximum:20}},additionalProperties:false}],
  ["mem-get","Fetch full memory details by ID.",{type:"object",properties:{ids:{type:"array",items:{type:"string"}},includeHistory:{type:"boolean"},limit:{type:"integer",minimum:1,maximum:50}},required:["ids"],additionalProperties:false}],
  ["mem-create","Save a memory manually.",{type:"object",properties:{title:{type:"string"},type:OT,narrative:{type:"string"},concepts:{type:"array",items:{type:"string"}},files:{type:"array",items:{type:"string"}},importance:{type:"integer",minimum:1,maximum:5},scope:{type:"string",enum:["project","user"]}},required:["title","type","narrative"],additionalProperties:false}],
  ["mem-revise","Revise an existing memory (creates new revision).",{type:"object",properties:{id:{type:"string"},title:{type:"string"},narrative:{type:"string"},type:OT,concepts:{type:"array",items:{type:"string"}},importance:{type:"integer",minimum:1,maximum:5},reason:{type:"string"}},required:["id"],additionalProperties:false}],
  ["mem-remove","Remove a memory (tombstone).",{type:"object",properties:{id:{type:"string"},reason:{type:"string"}},required:["id"],additionalProperties:false}],
  ["mem-export","Export project memories as JSON.",{type:"object",properties:{scope:{type:"string",enum:["project"]},type:OT,limit:{type:"integer"},format:{type:"string",enum:["json"]}},additionalProperties:false}],
  ["mem-import","Import memories from a JSON export.",{type:"object",properties:{payload:{type:"string"},mode:{type:"string",enum:["skip","merge","replace"]}},required:["payload"],additionalProperties:false}],
  ["mem-maintenance","Run folder-context maintenance.",{type:"object",properties:{action:{type:"string",enum:["folderContextDryRun","folderContextClean","folderContextRebuild","folderContextPurge"]}},required:["action"],additionalProperties:false}],
  ["mem-help","Show open-mem workflow guide.",{type:"object",properties:{},additionalProperties:false}],
];

export default PluginMod.define({
  id: "open-mem",
  async setup(ctx: any) {
    const project: string = ctx.location?.project?.canonical || ctx.location?.directory || process.cwd();
    const opts: any = ctx.options || {};
    if (opts.daemonUrl) process.env.OPEN_MEM_DAEMON_URL = String(opts.daemonUrl);
    // Compression model (OpenCode provider): opts.modelRef "provider/model-id"
    // or env OPEN_MEM_MODEL. Default: opencode/deepseek-v4.1-flash-free.
    // Set opts.modelRef=false to disable AI compression (daemon fallback path).
    const modelRef: string = String(opts.modelRef || process.env.OPEN_MEM_MODEL || "opencode/deepseek-v4.1-flash-free");
    const genModel = modelRef && modelRef !== "false" && modelRef.includes("/")
      ? { providerID: modelRef.slice(0, modelRef.indexOf("/")), id: modelRef.slice(modelRef.indexOf("/") + 1) }
      : null;
    await ensureDaemon(project);

    await ctx.tool.hook("execute.after", async (event: any) => {
      if (event.status !== "completed") return;
      const tool = String(event.tool || "");
      if (!tool || tool.startsWith("mem-")) return;
      const text = extractText(event.result);
      // Prefer AI compression via OpenCode's own provider (deepseek/big-pickle):
      // daemon only parses the XML result — no external API key needed.
      if (genModel && text.length >= 50) {
        try {
          const gen = await ctx.experimental.generate.text({
            model: genModel,
            prompt: buildCompressionPrompt(tool, text.slice(0, 50000)),
          });
          const generatedText = gen?.text || "";
          if (generatedText) {
            const r = await fetch(BASE + "/v1/compress-with-context", {
              method: "POST", headers: { "content-type": "application/json" },
              body: JSON.stringify({ sessionId: event.sessionID || "default", toolName: tool, toolOutput: text, generatedText }),
            });
            const j: any = await r.json().catch(() => null);
            if (r.ok && j?.observation) return;
          }
        } catch {}
      }
      void postPlatformEvent(toolExecuteAfterEnvelope(event));
    });

    // User prompt admissions -> chat.message observations (daemon enforces
    // min-length + private-block redaction in persist_chat_message).
    await ctx.session.hook("prompt", async (event: any) => {
      void postPlatformEvent(promptChatEnvelope(event.sessionID, event.prompt));
    });

    await ctx.session.hook("context", async (event: any) => {
      const text = await getContext("normal");
      if (text) event.system.push({ type: "text", text });
    });

    await ctx.session.hook("compaction", async (event: any) => {
      const text = await getContext("compaction");
      if (text) event.result = { summary: text };
    });

    await ctx.tool.transform((editor: any) => {
      editor.namespace({ name: "open-mem", description: "Persistent memory (Rust daemon backend)" });
      for (const [name, description, input] of TOOLS) {
        editor.add({
          name, description, input, options: { namespace: "open-mem" },
          execute: async (toolInput: any, context: any) => {
            try {
              const r = await fetch(BASE + "/v1/tools/" + encodeURIComponent(name), {
                method: "POST", headers: { "content-type": "application/json" },
                body: JSON.stringify({ args: toolInput || {}, sessionId: context?.sessionID || eventSession(context) }),
              });
              const text = await r.text();
              return { content: text };
            } catch (e: any) { return { content: `open-mem daemon unavailable: ${e?.message || e}` }; }
          },
        });
      }
    });

    const controller = new AbortController();
    void (async () => {
      try {
        for await (const event of ctx.event.subscribe({ types: ["session.created", "session.idle"], signal: controller.signal })) {
          const envelope = sessionEventEnvelope(event);
          if (!envelope) continue;
          const sid = (event as any)?.data?.sessionID || (event as any)?.sessionID || "default";
          void postPlatformEvent(envelope);
          // Idle additionally drains the compression queue + rebuilds
          // folder context (daemon IdleFlush only marks idle state).
          if ((event as any)?.type === "session.idle") {
            await post("/v1/process", { sessionId: sid });
            await post("/v1/maintenance/folder-context/rebuild", {});
          }
        }
      } catch {}
    })();
    return () => controller.abort();
  },
});
function eventSession(_c: any): string { return "default"; }
