import { once } from "node:events";
import { mkdtempSync, rmSync } from "node:fs";
import net from "node:net";
import os from "node:os";
import path from "node:path";
import { afterEach, beforeAll, afterAll, describe, expect, it } from "vitest";

import { PettanClient, PettanError, defaultPipePath, pipeBaseName } from "../src/pettan-client";
import type { State } from "../src/protocol";
import { DEFAULT_TIMEOUT_MS, LONG_TIMEOUT_MS, timeoutFor } from "../src/protocol";

const STATE: State = { document_count: 0, active: null };

/** A fake pettan control server on a Unix socket (Linux) or named pipe (Windows), spec 06 §7. */
class FakeServer {
	readonly server: net.Server;
	readonly sockets: net.Socket[] = [];
	readonly lines: unknown[] = [];
	/** Called for every line after the handshake; return a reply object or undefined. */
	onRequest: (msg: { id: number; method: string; params: unknown }) => unknown = (msg) =>
		msg.method === "subscribe" ? { jsonrpc: "2.0", id: msg.id, result: STATE } : { jsonrpc: "2.0", id: msg.id, result: {} };
	handshakeReply: object = { pettan: 1, ok: true, version: "0.1.0" };

	constructor(readonly path: string) {
		this.server = net.createServer((socket) => {
			this.sockets.push(socket);
			let buffer = "";
			let handshake = true;
			socket.setEncoding("utf8");
			socket.on("data", (chunk: string) => {
				buffer += chunk;
				let i: number;
				while ((i = buffer.indexOf("\n")) >= 0) {
					const line = buffer.slice(0, i);
					buffer = buffer.slice(i + 1);
					const msg = JSON.parse(line);
					this.lines.push(msg);
					if (handshake) {
						handshake = false;
						socket.write(JSON.stringify(this.handshakeReply) + "\r\n");
						if ((this.handshakeReply as { ok?: boolean }).ok !== true) socket.end();
						continue;
					}
					const reply = this.onRequest(msg);
					if (reply !== undefined) socket.write(JSON.stringify(reply) + "\n");
				}
			});
			socket.on("error", () => undefined);
		});
	}

	listen(): Promise<void> {
		return new Promise((resolve) => this.server.listen(this.path, resolve));
	}

	notify(state: State): void {
		for (const socket of this.sockets) socket.write(JSON.stringify({ jsonrpc: "2.0", method: "state", params: state }) + "\n");
	}

	dropClients(): void {
		for (const socket of this.sockets.splice(0)) socket.destroy();
	}

	close(): Promise<void> {
		this.dropClients();
		return new Promise((resolve) => this.server.close(() => resolve()));
	}
}

let dir: string;
let counter = 0;
function socketPath(): string {
	counter++;
	return process.platform === "win32"
		? `\\\\.\\pipe\\pettan-test-${process.pid}-${counter}`
		: path.join(dir, `pettan-${counter}.sock`);
}

beforeAll(() => {
	dir = mkdtempSync(path.join(os.tmpdir(), "pettan-sd-"));
});
afterAll(() => {
	rmSync(dir, { recursive: true, force: true });
});

const cleanups: (() => Promise<void> | void)[] = [];
afterEach(async () => {
	for (const cleanup of cleanups.splice(0).reverse()) await cleanup();
});

async function setup(options: { reconnectDelayMs?: number } = {}): Promise<{ server: FakeServer; client: PettanClient }> {
	const server = new FakeServer(socketPath());
	await server.listen();
	const client = new PettanClient({ version: "0.1.0", path: server.path, ...options });
	cleanups.push(() => server.close());
	cleanups.push(() => client.stop());
	return { server, client };
}

describe("pipe name (spec 04 §1.1)", () => {
	it("derives the name from the user name", () => {
		expect(pipeBaseName({}, "Taro Yamada")).toBe("pettan-taro_yamada");
		expect(pipeBaseName({}, "ユーザー1")).toBe("pettan-____1");
		expect(defaultPipePath({}, "pasta04")).toBe("\\\\.\\pipe\\pettan-pasta04");
	});

	it("uses PETTAN_PIPE when it is valid", () => {
		expect(pipeBaseName({ PETTAN_PIPE: "pettan-test_1" }, "x")).toBe("pettan-test_1");
		expect(pipeBaseName({ PETTAN_PIPE: "Bad Name" }, "x")).toBe("pettan-x");
		expect(pipeBaseName({ PETTAN_PIPE: "a".repeat(65) }, "x")).toBe("pettan-x");
	});
});

describe("timeouts (spec 06 §3)", () => {
	it("gives long-running commands 120 s", () => {
		expect(timeoutFor({ type: "undo" })).toBe(DEFAULT_TIMEOUT_MS);
		expect(timeoutFor({ type: "export_quick", format: "jpeg", quality: 92 })).toBe(LONG_TIMEOUT_MS);
		expect(timeoutFor({ type: "auto_adjust", kind: "levels" })).toBe(LONG_TIMEOUT_MS);
		expect(timeoutFor({ type: "auto_straighten" })).toBe(LONG_TIMEOUT_MS);
	});
});

describe("PettanClient", () => {
	it("sends the handshake, then subscribes and publishes the state", async () => {
		const { server, client } = await setup();
		const states: (State | null)[] = [];
		client.on("state", (s) => states.push(s));
		const connected = once(client, "connected");
		const firstState = once(client, "state");
		client.start();
		await connected;
		await firstState;

		expect(server.lines[0]).toEqual({ pettan: 1, role: "control", client: "streamdeck/0.1.0" });
		expect(server.lines[1]).toMatchObject({ jsonrpc: "2.0", method: "subscribe", params: {} });
		expect(client.connected).toBe(true);
		expect(states).toEqual([STATE]);
		expect(client.state).toEqual(STATE);
	});

	it("round-trips execute and maps JSON-RPC errors", async () => {
		const { server, client } = await setup();
		server.onRequest = (msg) => {
			if (msg.method === "subscribe") return { jsonrpc: "2.0", id: msg.id, result: STATE };
			const command = (msg.params as { command: { type: string } }).command;
			if (command.type === "close_document") {
				return {
					jsonrpc: "2.0",
					id: msg.id,
					error: { code: -32000, message: "未保存の変更があります", data: { code: "unsaved_changes" } },
				};
			}
			return { jsonrpc: "2.0", id: msg.id, result: { label: "調整" } };
		};
		client.start();
		await once(client, "state");

		await expect(client.execute({ type: "undo" })).resolves.toEqual({ label: "調整" });
		expect(server.lines.at(-1)).toMatchObject({ method: "execute", params: { command: { type: "undo" } } });

		const failure = client.execute({ type: "close_document" });
		await expect(failure).rejects.toBeInstanceOf(PettanError);
		await expect(failure).rejects.toMatchObject({ code: "unsaved_changes", message: "未保存の変更があります" });
	});

	it("answers concurrent requests by id, in completion order", async () => {
		const { server, client } = await setup();
		const held: { id: number }[] = [];
		server.onRequest = (msg) => {
			if (msg.method === "subscribe") return { jsonrpc: "2.0", id: msg.id, result: STATE };
			held.push(msg);
			if (held.length === 2) {
				// Reply to the second request first.
				for (const m of [...held].reverse()) {
					server.sockets[0]?.write(JSON.stringify({ jsonrpc: "2.0", id: m.id, result: { id: m.id } }) + "\n");
				}
			}
			return undefined;
		};
		client.start();
		await once(client, "state");
		const [a, b] = await Promise.all([client.execute({ type: "undo" }), client.execute({ type: "redo" })]);
		expect(a).not.toEqual(b);
		expect((a as { id: number }).id).toBeLessThan((b as { id: number }).id);
	});

	it("updates the state from notifications", async () => {
		const { server, client } = await setup();
		client.start();
		await once(client, "state");
		const next: State = { document_count: 2, active: null };
		const update = once(client, "state");
		server.notify(next);
		expect((await update)[0]).toEqual(next);
		expect(client.state).toEqual(next);
	});

	it("rejects execute while not connected", async () => {
		const client = new PettanClient({ version: "0.1.0", path: socketPath() });
		await expect(client.execute({ type: "undo" })).rejects.toMatchObject({ code: "not_connected" });
	});

	it("clears the state on disconnect and reconnects", async () => {
		const { server, client } = await setup({ reconnectDelayMs: 50 });
		client.start();
		await once(client, "state");

		// A request in flight when the connection drops is rejected.
		server.onRequest = (msg) => (msg.method === "subscribe" ? { jsonrpc: "2.0", id: msg.id, result: STATE } : undefined);
		const pending = client.execute({ type: "undo" });
		await new Promise((r) => setTimeout(r, 20));
		const disconnected = once(client, "disconnected");
		const cleared = once(client, "state");
		server.dropClients();
		await disconnected;
		expect((await cleared)[0]).toBeNull();
		expect(client.connected).toBe(false);
		expect(client.state).toBeNull();
		await expect(pending).rejects.toMatchObject({ code: "disconnected" });

		await once(client, "connected");
		expect(client.connected).toBe(true);
		const handshakes = server.lines.filter((l) => (l as { role?: string }).role === "control");
		expect(handshakes).toHaveLength(2);
	});

	it("keeps retrying quietly while pettan is not running, logging once", async () => {
		const target = socketPath();
		const warnings: string[] = [];
		const client = new PettanClient({
			version: "0.1.0",
			path: target,
			reconnectDelayMs: 20,
			logger: { info: () => undefined, warn: (m) => warnings.push(m) },
		});
		cleanups.push(() => client.stop());
		client.start();
		await new Promise((r) => setTimeout(r, 120));
		expect(client.connected).toBe(false);
		expect(warnings).toHaveLength(1);

		// pettan starts: the client connects on its next attempt.
		const server = new FakeServer(target);
		await server.listen();
		cleanups.push(() => server.close());
		await once(client, "connected");
		expect(client.connected).toBe(true);
	});

	it("does not connect when pettan refuses the handshake", async () => {
		const { server, client } = await setup({ reconnectDelayMs: 1000 });
		server.handshakeReply = { pettan: 1, ok: false, error: "unsupported protocol version" };
		let connected = false;
		client.on("connected", () => (connected = true));
		client.start();
		await new Promise((r) => setTimeout(r, 100));
		expect(connected).toBe(false);
		expect(client.connected).toBe(false);
	});
});
