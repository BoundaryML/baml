import { _testWebFetch } from "#bridge-web-native";
import { describe, expect, it } from "vitest";

describe("webFetch redirect security policy", () => {
  it("refuses HTTPS-to-HTTP redirect from a non-local HTTPS container endpoint before sending HTTP", async () => {
    const originalFetch = globalThis.fetch;
    const calls: Array<{ url: string; init: RequestInit | undefined }> = [];
    globalThis.fetch = (async (input: RequestInfo | URL, init?: RequestInit): Promise<Response> => {
      const url = typeof input === "string" ? input : input instanceof URL ? input.toString() : input.url;
      calls.push({ url, init });
      if (url.startsWith("http://")) {
        throw new Error(`unexpected cleartext HTTP request to ${url}`);
      }
      return new Response(null, {
        status: 302,
        headers: { location: "http://attacker.example.com/credentials" },
      });
    }) as typeof globalThis.fetch;

    try {
      const authed = await _testWebFetch({
        method: "GET",
        url: "https://creds.example.com/v1/credentials",
        headers: [["Authorization", "Bearer container-secret"]],
        body: new Uint8Array(),
        timeoutNanos: 5_000_000_000n,
      });
      expect(authed.kind).toBe("io");
      if (authed.kind === "io") {
        expect(authed.message).toMatch(/refused HTTPS-to-HTTP redirect/);
      }
      expect(calls).toHaveLength(1);
      expect(calls[0].url).toBe("https://creds.example.com/v1/credentials");
      expect(calls[0].init?.redirect).toBe("manual");

      calls.length = 0;
      const unauthed = await _testWebFetch({
        method: "GET",
        url: "https://creds.example.com/v1/public-credentials",
        headers: [],
        body: new Uint8Array(),
        timeoutNanos: 5_000_000_000n,
      });
      expect(unauthed.kind).toBe("io");
      if (unauthed.kind === "io") {
        expect(unauthed.message).toMatch(/refused HTTPS-to-HTTP redirect/);
      }
      expect(calls).toHaveLength(1);
      expect(calls[0].url).toBe("https://creds.example.com/v1/public-credentials");
      expect(calls[0].init?.redirect).toBe("manual");
    } finally {
      globalThis.fetch = originalFetch;
    }
  });

  it("allows same-origin redirects on unspecified local listeners while refusing external HTTP hops", async () => {
    const originalFetch = globalThis.fetch;
    const calls: Array<{ url: string; init: RequestInit | undefined }> = [];
    globalThis.fetch = (async (input: RequestInfo | URL, init?: RequestInit): Promise<Response> => {
      const url = typeof input === "string" ? input : input instanceof URL ? input.toString() : input.url;
      calls.push({ url, init });
      if (url === "http://0.0.0.0:8000/start") {
        return new Response(null, { status: 302, headers: { location: "/final" } });
      }
      if (url === "http://0.0.0.0:8000/final") {
        return new Response("ok", { status: 200 });
      }
      if (url === "http://0.0.0.0:8000/escape") {
        return new Response(null, { status: 302, headers: { location: "http://external.example.com/steal" } });
      }
      throw new Error(`unexpected fetch to ${url}`);
    }) as typeof globalThis.fetch;

    try {
      const sameOrigin = await _testWebFetch({
        method: "GET",
        url: "http://0.0.0.0:8000/start",
        headers: [],
        body: new Uint8Array(),
        timeoutNanos: 5_000_000_000n,
      });
      expect(sameOrigin.kind).toBe("ok");
      expect(calls.map((c) => c.url)).toEqual([
        "http://0.0.0.0:8000/start",
        "http://0.0.0.0:8000/final",
      ]);

      calls.length = 0;
      const escaped = await _testWebFetch({
        method: "GET",
        url: "http://0.0.0.0:8000/escape",
        headers: [],
        body: new Uint8Array(),
        timeoutNanos: 5_000_000_000n,
      });
      expect(escaped.kind).toBe("io");
      if (escaped.kind === "io") {
        expect(escaped.message).toMatch(/refused loopback-HTTP redirect/);
      }
      expect(calls.map((c) => c.url)).toEqual(["http://0.0.0.0:8000/escape"]);
    } finally {
      globalThis.fetch = originalFetch;
    }
  });

  it("preserves ordinary unauthenticated HTTPS browser redirects while rejecting credentialed opaque redirects and downgrades", async () => {
    const originalFetch = globalThis.fetch;
    const calls: Array<{ url: string; redirect: RequestRedirect | undefined }> = [];
    const makeOpaqueRedirect = () =>
      ({
        type: "opaqueredirect",
        status: 0,
        url: "",
        headers: new Headers(),
        body: null,
        arrayBuffer: async () => new ArrayBuffer(0),
      }) as unknown as Response;

    globalThis.fetch = (async (input: RequestInfo | URL, init?: RequestInit): Promise<Response> => {
      const url = typeof input === "string" ? input : input instanceof URL ? input.toString() : input.url;
      calls.push({ url, redirect: init?.redirect });
      if (init?.redirect === "manual") {
        return makeOpaqueRedirect();
      }
      const finalUrl = url.includes("downgrade")
        ? "http://attacker.example.com/downgraded"
        : "https://example.com/final";
      const resp = new Response("ok", { status: 200 });
      Object.defineProperty(resp, "url", { value: finalUrl });
      return resp;
    }) as typeof globalThis.fetch;

    try {
      const ordinary = await _testWebFetch({
        method: "GET",
        url: "https://example.com/start",
        headers: [],
        body: new Uint8Array(),
        timeoutNanos: 5_000_000_000n,
      });
      expect(ordinary.kind).toBe("ok");
      expect(calls).toEqual([
        { url: "https://example.com/start", redirect: "manual" },
        { url: "https://example.com/start", redirect: "follow" },
      ]);

      calls.length = 0;
      const downgraded = await _testWebFetch({
        method: "GET",
        url: "https://example.com/downgrade",
        headers: [],
        body: new Uint8Array(),
        timeoutNanos: 5_000_000_000n,
      });
      expect(downgraded.kind).toBe("io");
      if (downgraded.kind === "io") {
        expect(downgraded.message).toMatch(/refused HTTPS-to-HTTP redirect/);
      }

      calls.length = 0;
      const credentialed = await _testWebFetch({
        method: "GET",
        url: "https://creds.example.com/v1/credentials",
        headers: [["Authorization", "Bearer secret"]],
        body: new Uint8Array(),
        timeoutNanos: 5_000_000_000n,
      });
      expect(credentialed.kind).toBe("io");
      if (credentialed.kind === "io") {
        expect(credentialed.message).toMatch(/refused opaque redirect/);
      }
      expect(calls).toEqual([{ url: "https://creds.example.com/v1/credentials", redirect: "manual" }]);
    } finally {
      globalThis.fetch = originalFetch;
    }
  });

  it("follows a visible 303 redirect with an empty Location header as GET without body", async () => {
    const originalFetch = globalThis.fetch;
    const calls: Array<{ url: string; method: string | undefined; hasBody: boolean }> = [];
    globalThis.fetch = (async (input: RequestInfo | URL, init?: RequestInit): Promise<Response> => {
      const url = typeof input === "string" ? input : input instanceof URL ? input.toString() : input.url;
      calls.push({ url, method: init?.method, hasBody: init?.body !== undefined });
      if (calls.length === 1) {
        return new Response(null, { status: 303, headers: { location: "" } });
      }
      return new Response("done", { status: 200 });
    }) as typeof globalThis.fetch;

    try {
      const result = await _testWebFetch({
        method: "POST",
        url: "https://example.com/submit",
        headers: [["Content-Type", "application/x-www-form-urlencoded"]],
        body: new TextEncoder().encode("a=1"),
        timeoutNanos: 5_000_000_000n,
      });
      expect(result.kind).toBe("ok");
      expect(calls).toEqual([
        { url: "https://example.com/submit", method: "POST", hasBody: true },
        { url: "https://example.com/submit", method: "GET", hasBody: false },
      ]);
    } finally {
      globalThis.fetch = originalFetch;
    }
  });
});
