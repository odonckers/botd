// botd's tools for pi. Written by botd for one thread, and loaded by pi with
// `-e`. It speaks MCP over HTTP to botd's tool endpoint itself, so no pi MCP
// client is involved and no `mcp.json` is read. CONFIG is defined above this
// line by botd: the endpoint's url and the path of the file holding its token.
import { readFileSync, unlinkSync } from "node:fs";

const PROTOCOL_VERSION = "2025-06-18";
const PREFIX = "mcp__botd__";
// pi may load this file again in the same process, when it replaces the
// session. The token is read from its file once and kept here, never in pi's
// environment or on disk past that read.
const KEEP = Symbol.for("botd.pi.tools.token");

function takeToken() {
  if (globalThis[KEEP]) return globalThis[KEEP];
  const token = readFileSync(CONFIG.tokenFile, "utf8").trim();
  try {
    unlinkSync(CONFIG.tokenFile);
  } catch {}
  globalThis[KEEP] = token;
  return token;
}

class Endpoint {
  #token;
  #session = null;
  #next = 1;

  constructor(token) {
    this.#token = token;
  }

  async #post(body, signal) {
    const headers = {
      Authorization: `Bearer ${this.#token}`,
      "Content-Type": "application/json",
      Accept: "application/json",
      "MCP-Protocol-Version": PROTOCOL_VERSION,
    };
    if (this.#session) headers["Mcp-Session-Id"] = this.#session;
    const response = await fetch(CONFIG.url, {
      method: "POST",
      headers,
      body: JSON.stringify(body),
      signal,
    });
    const session = response.headers.get("Mcp-Session-Id");
    if (session) this.#session = session;
    if (!response.ok) {
      throw new Error(`botd's tool endpoint answered ${response.status}`);
    }
    return response;
  }

  async notify(method) {
    await this.#post({ jsonrpc: "2.0", method });
  }

  async request(method, params, signal) {
    const id = this.#next++;
    const response = await this.#post({ jsonrpc: "2.0", id, method, params }, signal);
    const reply = await response.json();
    if (reply.error) {
      throw new Error(reply.error.message ?? JSON.stringify(reply.error));
    }
    return reply.result ?? {};
  }
}

export default async function (pi) {
  const endpoint = new Endpoint(takeToken());
  await endpoint.request("initialize", {
    protocolVersion: PROTOCOL_VERSION,
    capabilities: {},
    clientInfo: { name: "botd-pi", version: "1" },
  });
  await endpoint.notify("notifications/initialized");
  let cursor;
  do {
    const page = await endpoint.request("tools/list", cursor ? { cursor } : {});
    for (const tool of page.tools ?? []) {
      pi.registerTool({
        name: PREFIX + tool.name,
        label: tool.name,
        description: tool.description ?? "",
        parameters: tool.inputSchema ?? { type: "object", properties: {} },
        async execute(_id, params, signal) {
          const result = await endpoint.request(
            "tools/call",
            { name: tool.name, arguments: params },
            signal,
          );
          const content = (result.content ?? []).map((part) =>
            typeof part.text === "string" ? { type: "text", text: part.text } : { type: "text", text: JSON.stringify(part) },
          );
          if (result.isError) {
            throw new Error(content.map((part) => part.text).join("\n") || "the tool failed");
          }
          return { content, details: {} };
        },
      });
    }
    cursor = page.nextCursor;
  } while (cursor);
}
