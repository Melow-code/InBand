/**
 * @file The InBand plugin for OpenCode 2.
 *
 * OpenCode gives each plugin tool the sessionID of the session that calls it, and the model cannot
 * change this value. The plugin gives the sessionID to the `inband` binary, which signs each
 * request for that session. OpenCode loads only JavaScript plugins, so the plugin stays thin: all
 * the logic is in the binary.
 *
 * The plugin also puts the InBand identity and protocol of each session in its system prompt, and
 * runs the /lead, /join and /solo commands that the user types.
 *
 * OpenCode 2 loads this directory. OpenCode 1 loads `plugin/inband.js` and no directory, and
 * OpenCode 2 cannot run that file. `Plugin.define` of `@opencode/plugin` only returns its argument,
 * so the plugin does not import it.
 */

import { spawn } from "node:child_process";

/** The `inband` binary. The installer writes its full path here. */
const BIN = process.env.INBAND_BIN || "inband";

/** How long the plugin keeps the protocol text of a session. */
const CONTEXT_TTL_MS = 60_000;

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
    const child = spawn(BIN, args, { stdio: ["pipe", "pipe", "pipe"], signal, windowsHide: true });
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
 * Waits for the mail of the sessions, and wakes them in this process: OpenCode needs
 * no open port. The binary says when a session must wake, and ends at once for a session in no
 * team.
 *
 * @param {(sessionID: string, text: string) => Promise<unknown>} wake
 */
function sessionWaits(wake) {
  const children = new Map();
  const resumed = new Set();
  let closed = false;
  // A resumed wait leaves the session to another OpenCode that waits for it already. The first use
  // of the session here takes the wait.
  function start(sessionID, isResumed = false) {
    if (closed) return;
    if (children.has(sessionID)) {
      if (isResumed || !resumed.delete(sessionID)) return;
      children.get(sessionID).kill();
    }
    if (isResumed) resumed.add(sessionID);
    const args = ["opencode", "--session", sessionID, "wait", ...(isResumed ? ["--resumed"] : [])];
    const child = spawn(BIN, args, { stdio: ["pipe", "pipe", "ignore"], windowsHide: true });
    children.set(sessionID, child);
    let text = "";
    child.stdout.on("data", (chunk) => (text += chunk));
    child.stdin.on("error", () => {});
    const forget = () => {
      if (children.get(sessionID) !== child) return;
      children.delete(sessionID);
      resumed.delete(sessionID);
    };
    child.on("error", forget);
    child.on("close", async () => {
      forget();
      // Also the text of a wait that the first use of the session just ended: it comes once.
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

/** The most sessions that wait for their mail again when the plugin loads. */
const RESUMED_SESSIONS = 20;

/**
 * Starts the waits of the last sessions of this location. After a restart of OpenCode, a session of a
 * team must wake before its first use. The wait of a session in no team ends at once.
 */
async function resumeWaits(ctx, waits) {
  try {
    const directory = ctx.location.directory;
    const page = await ctx.session.list({ directory, parentID: null, archived: false, limit: RESUMED_SESSIONS });
    for (const session of page.data) {
      if (!session.parentID && session.location?.directory === directory) waits.start(session.id, true);
    }
  } catch (error) {
    console.error(`[inband] no waits: ${error?.message ?? error}`);
  }
}

/** Returns the JSON Schema of a tool without the `$schema` key of the dialect. */
function plainSchema(schema) {
  const { $schema, ...rest } = schema ?? {};
  return { type: "object", properties: {}, ...rest };
}

/** The text of a team command file, which OpenCode submits as a prompt: its command and arguments. */
const COMMAND_TEXT = /^The InBand plugin runs this command \((lead|join|solo)\)\. Its result replaces this text\. ?(.*)$/s;

/** The plugin: the InBand tools, the protocol in the system prompt, the team commands, the wakes. */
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

  // Not awaited: OpenCode waits for the setup of its plugins.
  resumeWaits(ctx, waits);

  return () => waits.stop();
}

export default { id: "inband", setup };
