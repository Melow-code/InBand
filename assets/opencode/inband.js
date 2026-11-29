/**
 * @file The InBand plugin for OpenCode.
 *
 * OpenCode gives each plugin tool the sessionID of the session that calls it, and the model cannot
 * change this value. The plugin gives the sessionID to the `inband` binary, which signs each
 * request for that session. OpenCode loads only JavaScript plugins, so the plugin stays thin: all
 * the logic is in the binary.
 *
 * The plugin also puts the InBand identity and protocol of each session in its system prompt, and
 * runs the /lead, /join and /solo commands that the user types.
 *
 * OpenCode 1 and OpenCode 2 load the same file: the default export has a `server()` for 1 and a
 * `setup()` for 2. The plugin imports no package of OpenCode at its start, because each version
 * has another one.
 */

import { spawn } from "node:child_process";

/** The `inband` binary. The installer writes its full path here. */
const BIN = process.env.INBAND_BIN || "inband";

/** How long the plugin keeps the protocol text of a session. */
const CONTEXT_TTL_MS = 60_000;

/** The commands that change the team of a session. */
const TEAM_COMMANDS = new Set(["lead", "join", "solo"]);

/**
 * Runs the `inband` binary.
 *
 * @param {string[]} args The arguments, for example `["opencode", "tools"]`.
 * @param {string} [input] The text for the standard input.
 * @param {AbortSignal} [signal] Stops the binary when OpenCode cancels the call.
 * @returns {Promise<{ok: boolean, text: string}>} `ok` for exit code 0; `text` is the output, or
 *   the error text.
 */
function runInband(args, input, signal) {
  return new Promise((resolve) => {
    const child = spawn(BIN, args, { stdio: ["pipe", "pipe", "pipe"], signal });
    let out = "";
    let err = "";
    child.stdout.on("data", (chunk) => (out += chunk));
    child.stderr.on("data", (chunk) => (err += chunk));
    child.on("error", (error) => resolve({ ok: false, text: `inband: ${error.message}` }));
    child.on("close", (code) => resolve({ ok: code === 0, text: (code === 0 ? out : err || out).trim() }));
    child.stdin.end(input ?? "");
  });
}

/**
 * Reads the tool list of the binary. Each tool has a name, a description and a JSON Schema.
 *
 * @returns {Promise<Array<{name: string, description: string, inputSchema?: object}>>} The tools;
 *   none when the binary cannot run.
 */
async function listTools() {
  const listed = await runInband(["opencode", "tools"]);
  if (!listed.ok) {
    console.error(`[inband] no tools: ${listed.text}`);
    return [];
  }
  try {
    return JSON.parse(listed.text);
  } catch (error) {
    console.error(`[inband] invalid tool list: ${error.message}`);
    return [];
  }
}

/**
 * Returns a function that gives the identity and the protocol of a session, kept for one minute,
 * and its cache. The request also binds the mailbox to the session, so that wakes go to this
 * session.
 */
function sessionContexts() {
  const contexts = new Map();
  async function get(sessionID) {
    const cached = contexts.get(sessionID);
    if (cached && Date.now() - cached.at < CONTEXT_TTL_MS) return cached.text;
    const result = await runInband(["opencode", "--session", sessionID, "context"]);
    const text = result.ok ? result.text : `InBand is not available for this session: ${result.text}`;
    contexts.set(sessionID, { text, at: Date.now() });
    return text;
  }
  return { get, forget: (sessionID) => contexts.delete(sessionID) };
}

/**
 * Runs /lead, /join or /solo for a session, and returns the text that the model gets.
 *
 * @param {string} sessionID
 * @param {string} command
 * @param {string} argument
 * @returns {Promise<string>}
 */
async function teamCommand(sessionID, command, argument) {
  const result = await runInband(["opencode", "--session", sessionID, "team", command, argument]);
  return result.ok
    ? `${result.text}\n\nTell the user in one line what changed.`
    : `The InBand command failed: ${result.text}\n\nTell the user this error in one line.`;
}

/**
 * Converts one JSON Schema property to a zod type: the binary describes the tool arguments with
 * JSON Schema, and OpenCode 1 wants zod.
 *
 * @param {object} z The zod of OpenCode.
 * @param {object} schema The JSON Schema of the argument.
 * @param {boolean} required False makes the argument optional.
 * @returns {import("zod").ZodTypeAny}
 */
function toZod(z, schema, required) {
  let type;
  switch (schema.type) {
    case "string": type = z.string(); break;
    case "integer": type = z.number().int(); break;
    case "number": type = z.number(); break;
    case "boolean": type = z.boolean(); break;
    default: type = z.any();
  }
  if (schema.description) type = type.describe(schema.description);
  return required ? type : type.optional();
}

/** The plugin for OpenCode 1: the InBand tools, the protocol in the system prompt, and the commands. */
async function server() {
  const { tool } = await import("@opencode-ai/plugin");
  const contexts = sessionContexts();
  const definitions = {};
  for (const { name, description, inputSchema } of await listTools()) {
    const required = new Set(inputSchema?.required ?? []);
    const args = {};
    for (const [key, schema] of Object.entries(inputSchema?.properties ?? {})) {
      args[key] = toZod(tool.schema, schema, required.has(key));
    }
    definitions[`inband_${name}`] = tool({
      description,
      args,
      async execute(values, context) {
        const result = await runInband(
          ["opencode", "--session", context.sessionID, "tool", name],
          JSON.stringify(values),
          context.abort,
        );
        return result.text;
      },
    });
  }

  return {
    tool: definitions,

    /** Adds the InBand identity and protocol to the system prompt of each request. */
    async "experimental.chat.system.transform"(input, output) {
      if (input.sessionID) output.system.push(await contexts.get(input.sessionID));
    },

    /**
     * Runs /lead, /join and /solo, and replaces the command text with the result: the model then
     * tells the user what changed, and the next request gets the new protocol.
     */
    async "command.execute.before"(input, output) {
      if (!TEAM_COMMANDS.has(input.command)) return;
      const text = await teamCommand(input.sessionID, input.command, input.arguments ?? "");
      contexts.forget(input.sessionID);
      for (const part of output.parts) if (part.type === "text") part.text = text;
    },
  };
}

/**
 * Waits for the mail of the sessions of OpenCode 2, and wakes them in this process: OpenCode needs
 * no open port. The binary says when a session must wake, and ends at once for a session in no
 * team.
 *
 * @param {(sessionID: string, text: string) => Promise<unknown>} wake
 */
function sessionWaits(wake) {
  const children = new Map();
  let closed = false;
  function start(sessionID) {
    if (closed || children.has(sessionID)) return;
    const child = spawn(BIN, ["opencode", "--session", sessionID, "wait"], { stdio: ["pipe", "pipe", "ignore"] });
    children.set(sessionID, child);
    let text = "";
    child.stdout.on("data", (chunk) => (text += chunk));
    child.stdin.on("error", () => {});
    child.on("error", () => children.delete(sessionID));
    child.on("close", async () => {
      if (children.get(sessionID) === child) children.delete(sessionID);
      if (closed || !text.trim()) return;
      try {
        await wake(sessionID, text.trim());
      } catch (error) {
        console.error(`[inband] no wake: ${error?.message ?? error}`);
      }
      start(sessionID);
    });
  }
  function stop() {
    closed = true;
    for (const child of children.values()) child.kill();
  }
  return { start, stop };
}

/** Returns the JSON Schema of a tool without the `$schema` key of the dialect. */
function plainSchema(schema) {
  const { $schema, ...rest } = schema ?? {};
  return { type: "object", properties: {}, ...rest };
}

/** The text of a team command file, which OpenCode 2 submits as a prompt: its command and arguments. */
const COMMAND_TEXT = /^The InBand plugin runs this command \((lead|join|solo)\)\. Its result replaces this text\. ?(.*)$/s;

/** The plugin for OpenCode 2: the same, and the wakes. */
async function setup(ctx) {
  const tools = await listTools();
  const contexts = sessionContexts();
  const waits = sessionWaits((sessionID, text) => ctx.session.synthetic({ sessionID, text, resume: true }));

  await ctx.tool.transform((editor) => {
    for (const { name, description, inputSchema } of tools) {
      editor.add({
        name: `inband_${name}`,
        description,
        input: plainSchema(inputSchema),
        async execute(values, context) {
          const result = await runInband(
            ["opencode", "--session", context.sessionID, "tool", name],
            JSON.stringify(values ?? {}),
            context.signal,
          );
          return { content: result.text };
        },
      });
    }
  });

  await ctx.session.hook("context", async (event) => {
    if (!event.sessionID) return;
    event.system.push({ type: "text", text: await contexts.get(event.sessionID) });
    waits.start(event.sessionID);
  });

  // The command files of InBand become prompts. Mail and wakes never do. The prompt of a subagent
  // comes from a model, which must not change a team: only a session of the user counts.
  await ctx.session.hook("prompt", async (event) => {
    const match = COMMAND_TEXT.exec((event.prompt?.text ?? "").trim());
    if (!match) return;
    const session = await ctx.session.get({ sessionID: event.sessionID });
    if (session.parentID) return;
    event.prompt.text = await teamCommand(event.sessionID, match[1], match[2].trim());
    contexts.forget(event.sessionID);
  });

  return () => waits.stop();
}

export default { id: "inband", server, setup };
