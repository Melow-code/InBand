// A mock of the Responses API for tests/codex_windows.ps1: answers "ok", and writes each request to
// a file. usage: node mock_responses.js <port> <file>
const fs = require("node:fs");
const [port, file] = process.argv.slice(2);
require("node:http")
  .createServer((request, response) => {
    let body = "";
    request.on("data", (chunk) => (body += chunk));
    request.on("end", () => {
      fs.appendFileSync(file, `${request.url}\n${body}\n`);
      if (request.method !== "POST" || !request.url.endsWith("/responses")) {
        response.writeHead(404);
        return response.end();
      }
      response.writeHead(200, { "content-type": "text/event-stream" });
      const send = (type, data) => response.write(`event: ${type}\ndata: ${JSON.stringify({ type, ...data })}\n\n`);
      send("response.created", { response: { id: "resp_1" } });
      const content = [{ type: "output_text", text: "ok" }];
      send("response.output_item.done", { item: { type: "message", role: "assistant", id: "msg_1", content } });
      const usage = { input_tokens: 1, input_tokens_details: null, output_tokens: 1, output_tokens_details: null, total_tokens: 2 };
      send("response.completed", { response: { id: "resp_1", usage } });
      response.end();
    });
  })
  .listen(Number(port), "127.0.0.1");
