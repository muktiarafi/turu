import { afterEach, describe, expect, it, vi } from "vitest";
import {
  authHeaders,
  botPath,
  commanded,
  configureApi,
  HttpError,
  postBot,
  readEvents,
} from "../src/lib/api";

function makeStreamResponse(chunks: readonly string[]): Response {
  const encoder = new TextEncoder();
  const body = new ReadableStream<Uint8Array>({
    start(controller) {
      for (const chunk of chunks) {
        controller.enqueue(encoder.encode(chunk));
      }
      controller.close();
    },
  });
  return new Response(body, { status: 200 });
}

describe("HTTP & SSE transport helpers", () => {
  afterEach(() => {
    vi.restoreAllMocks();
    commanded.clear();
    configureApi(() => "", () => {});
  });

  it("parses SSE events across chunk splits, multi-line data, and split CRLF delimiters", async () => {
    const received: string[] = [];
    const response = makeStreamResponse([
      ": ping\r",
      "\n\r",
      "\nevent: other\r\ndata: ignored\r\n\r\n",
      "event: state\r\ndata: line1\r",
      "\ndata: line2\r",
      "\n\r",
      "\nevent: state\ndata: final\n\n",
    ]);
    await readEvents(response, "state", (data) => received.push(data));
    expect(received).toEqual(["line1\nline2", "final"]);
  });

  it("encodes bot paths and attaches Bearer auth when configured", () => {
    expect(botPath("remote:vps 1:tab:0", "/script/stop")).toBe(
      "/api/bots/remote%3Avps%201%3Atab%3A0/script/stop",
    );
    expect(authHeaders()).toEqual({});
    configureApi(() => "secret-token", () => {});
    expect(authHeaders()).toEqual({ Authorization: "Bearer secret-token" });
  });

  it("tracks self-initiated session commands and triggers unauthorized callback on 401", async () => {
    const onUnauthorized = vi.fn();
    configureApi(() => "k", onUnauthorized);

    vi.spyOn(globalThis, "fetch").mockResolvedValueOnce(
      new Response(JSON.stringify({ ok: true }), { status: 200 }),
    );
    await postBot("tab:0", "/script/stop");
    expect(commanded.has("tab:0")).toBe(true);
    expect(onUnauthorized).not.toHaveBeenCalled();

    vi.spyOn(globalThis, "fetch").mockResolvedValueOnce(
      new Response(JSON.stringify({ error: "unauthorized" }), { status: 401 }),
    );
    await expect(postBot("tab:0", "/map/house")).rejects.toThrow(HttpError);
    expect(onUnauthorized).toHaveBeenCalledTimes(1);
  });
});
