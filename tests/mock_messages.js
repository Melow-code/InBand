// A mock of the Messages API for tests/claude_windows.ps1: answers "ok", and writes each request to
// a file. usage: node mock_messages.js <port> <file>
const fs = require("node:fs");
const [port, file] = process.argv.slice(2);
require("node:http")
  .createServer((request, response) => {
    let body = "";
    request.on("data", (chunk) => (body += chunk));
    request.on("end", () => {
      fs.appendFileSync(file, `${request.url}\n${body}\n`);
      const usage = { input_tokens: 1, output_tokens: 1 };
      const message = { id: "msg_1", type: "message", role: "assistant", model: "mock", usage };
      if (!request.url.startsWith("/v1/messages?") && request.url !== "/v1/messages") {
        response.writeHead(200, { "content-type": "application/json" });
        return response.end(JSON.stringify(usage));
      }
      if (!body.includes('"stream":true')) {
        response.writeHead(200, { "content-type": "application/json" });
        const content = [{ type: "text", text: "ok" }];
        return response.end(JSON.stringify({ ...message, content, stop_reason: "end_turn" }));
      }
      response.writeHead(200, { "content-type": "text/event-stream" });
      const send = (type, data) => response.write(`event: ${type}\ndata: ${JSON.stringify({ type, ...data })}\n\n`);
      send("message_start", { message: { ...message, content: [], stop_reason: null } });
      send("content_block_start", { index: 0, content_block: { type: "text", text: "" } });
      send("content_block_delta", { index: 0, delta: { type: "text_delta", text: "ok" } });
      send("content_block_stop", { index: 0 });
      send("message_delta", { delta: { stop_reason: "end_turn" }, usage });
      send("message_stop", {});
      response.end();
    });
  })
  .listen(Number(port), "127.0.0.1");
