import { EventEmitter } from "node:events";
import net from "node:net";
import os from "node:os";

import { DEFAULT_TIMEOUT_MS, timeoutFor, type Command, type State } from "./protocol";

/** Pipe protocol number of the handshake (spec 04 §1.4). */
const PROTOCOL = 1;
/** Line length limit (spec 04 §1.3). */
const MAX_LINE_BYTES = 64 * 1024 * 1024;
/** Delay before reconnecting after a disconnect or a failed attempt (spec 06 §3). */
export const RECONNECT_DELAY_MS = 2_000;

export interface Logger {
	info(message: string): void;
	warn(message: string): void;
}

export interface PettanClientOptions {
	/** Client version sent in the handshake as `streamdeck/<version>`. */
	version: string;
	/**
	 * Path passed to `net.connect`. Defaults to the pipe name from spec 04 §1.1.
	 * Tests substitute a Unix socket path here.
	 */
	path?: string;
	logger?: Logger;
	/** Reconnect delay; tests shorten it. Defaults to RECONNECT_DELAY_MS. */
	reconnectDelayMs?: number;
}

/** Error returned by pettan (JSON-RPC error `data.code`, spec 04 §5.1), or a client-side failure. */
export class PettanError extends Error {
	constructor(
		message: string,
		/** `ErrorCode` from spec 01 §10, or `not_connected` / `timeout` / `disconnected` for client-side failures. */
		readonly code: string,
	) {
		super(message);
		this.name = "PettanError";
	}
}

/** `{name}` of the pipe (spec 04 §1.1). */
export function pipeBaseName(env: NodeJS.ProcessEnv, username: string): string {
	const override = env.PETTAN_PIPE;
	if (override !== undefined && /^[a-z0-9_-]{1,64}$/.test(override)) {
		return override;
	}
	// Per code point, like the Rust side: lowercase, then replace everything outside [a-z0-9].
	return "pettan-" + username.toLowerCase().replace(/[^a-z0-9]/gu, "_");
}

export function defaultPipePath(env: NodeJS.ProcessEnv = process.env, username = os.userInfo().username): string {
	return "\\\\.\\pipe\\" + pipeBaseName(env, username);
}

interface Pending {
	resolve(value: unknown): void;
	reject(error: Error): void;
	timer: NodeJS.Timeout;
}

interface ClientEvents {
	state: [State | null];
	connected: [];
	disconnected: [];
}

/**
 * Connection to pettan's control API over the named pipe (spec 06 §3).
 * Never starts pettan itself; it keeps retrying quietly until pettan is running.
 */
export class PettanClient extends EventEmitter<ClientEvents> {
	/** Latest state; `null` while not connected. */
	state: State | null = null;
	/** True after the handshake succeeded, until the connection closes. */
	connected = false;

	private readonly path: string;
	private readonly version: string;
	private readonly logger: Logger | undefined;
	private readonly reconnectDelayMs: number;
	private socket: net.Socket | null = null;
	private handshakeDone = false;
	private buffer = "";
	private nextId = 1;
	private readonly pending = new Map<number, Pending>();
	private reconnectTimer: NodeJS.Timeout | null = null;
	private handshakeTimer: NodeJS.Timeout | null = null;
	private running = false;
	/** Whether the current run of failures has been logged ("log only the first time"). */
	private failureLogged = false;

	constructor(options: PettanClientOptions) {
		super();
		// Every action class listens for "state"; that is not a leak.
		this.setMaxListeners(0);
		this.version = options.version;
		this.path = options.path ?? defaultPipePath();
		this.logger = options.logger;
		this.reconnectDelayMs = options.reconnectDelayMs ?? RECONNECT_DELAY_MS;
	}

	/** Starts connecting, and keeps reconnecting after disconnects until `stop()`. */
	start(): void {
		if (this.running) return;
		this.running = true;
		this.connect();
	}

	/** Closes the connection and stops reconnecting. */
	stop(): void {
		this.running = false;
		if (this.reconnectTimer !== null) {
			clearTimeout(this.reconnectTimer);
			this.reconnectTimer = null;
		}
		this.socket?.destroy();
	}

	/** Sends `execute` (spec 04 §5.1). Rejects with a `PettanError` when not connected. */
	execute(command: Command): Promise<unknown> {
		return this.request("execute", { command }, timeoutFor(command));
	}

	private request(method: string, params: object, timeoutMs: number): Promise<unknown> {
		const socket = this.socket;
		if (!this.connected || socket === null) {
			return Promise.reject(new PettanError("pettan に接続していません", "not_connected"));
		}
		const id = this.nextId++;
		return new Promise((resolve, reject) => {
			const timer = setTimeout(() => {
				this.pending.delete(id);
				reject(new PettanError(`pettan からの応答がありません(${method})`, "timeout"));
			}, timeoutMs);
			this.pending.set(id, { resolve, reject, timer });
			socket.write(JSON.stringify({ jsonrpc: "2.0", id, method, params }) + "\n");
		});
	}

	private connect(): void {
		this.reconnectTimer = null;
		this.handshakeDone = false;
		this.buffer = "";
		const socket = net.connect(this.path);
		this.socket = socket;
		socket.setEncoding("utf8");
		socket.on("connect", () => {
			const hello = { pettan: PROTOCOL, role: "control", client: `streamdeck/${this.version}` };
			socket.write(JSON.stringify(hello) + "\n");
			// pettan answers the handshake at once; a silent server would otherwise leave us stuck.
			this.handshakeTimer = setTimeout(() => {
				this.logFailure("pettan がハンドシェイクに応答しません");
				socket.destroy();
			}, DEFAULT_TIMEOUT_MS);
		});
		socket.on("data", (chunk: string) => this.onData(socket, chunk));
		socket.on("error", (err) => this.logFailure(`pettan に接続できません: ${err.message}`));
		socket.on("close", () => this.onClose(socket));
	}

	private onData(socket: net.Socket, chunk: string): void {
		if (socket !== this.socket) return;
		this.buffer += chunk;
		let newline: number;
		while ((newline = this.buffer.indexOf("\n")) >= 0) {
			const line = this.buffer.slice(0, newline).replace(/\r$/, "");
			this.buffer = this.buffer.slice(newline + 1);
			if (line.trim() === "") continue;
			this.onLine(socket, line);
			if (socket.destroyed) return;
		}
		// Approximation in UTF-16 code units; enough to stop unbounded growth.
		if (this.buffer.length > MAX_LINE_BYTES) {
			this.logFailure("pettan からの行が長すぎるため切断しました");
			socket.destroy();
		}
	}

	private onLine(socket: net.Socket, line: string): void {
		let message: unknown;
		try {
			message = JSON.parse(line);
		} catch {
			this.logFailure("pettan から解釈できない行を受け取ったため切断しました");
			socket.destroy();
			return;
		}
		if (typeof message !== "object" || message === null) return;
		const msg = message as Record<string, unknown>;

		if (!this.handshakeDone) {
			if (msg.ok !== true) {
				this.logFailure(`pettan がハンドシェイクを拒否しました: ${String(msg.error ?? "不明な理由")}`);
				socket.destroy();
				return;
			}
			this.handshakeDone = true;
			this.clearHandshakeTimer();
			this.connected = true;
			this.failureLogged = false;
			this.logger?.info(`pettan に接続しました(${String(msg.version ?? "?")})`);
			this.emit("connected");
			this.request("subscribe", {}, DEFAULT_TIMEOUT_MS).then(
				(state) => {
					if (socket === this.socket && this.connected) this.setState(state as State);
				},
				(err: Error) => this.logger?.warn(`状態の購読に失敗しました: ${err.message}`),
			);
			return;
		}

		if (typeof msg.id === "number") {
			const pending = this.pending.get(msg.id);
			if (pending === undefined) return; // timed out already
			this.pending.delete(msg.id);
			clearTimeout(pending.timer);
			if (msg.error !== undefined && msg.error !== null) {
				const error = msg.error as { message?: unknown; data?: { code?: unknown } };
				pending.reject(
					new PettanError(
						String(error.message ?? "pettan がエラーを返しました"),
						typeof error.data?.code === "string" ? error.data.code : "internal",
					),
				);
			} else {
				pending.resolve(msg.result);
			}
			return;
		}

		if (msg.method === "state" && typeof msg.params === "object" && msg.params !== null) {
			this.setState(msg.params as State);
		}
	}

	private setState(state: State | null): void {
		this.state = state;
		this.emit("state", state);
	}

	private onClose(socket: net.Socket): void {
		if (socket !== this.socket) return;
		this.socket = null;
		this.clearHandshakeTimer();
		for (const [id, pending] of this.pending) {
			clearTimeout(pending.timer);
			pending.reject(new PettanError("pettan との接続が切れました", "disconnected"));
			this.pending.delete(id);
		}
		if (this.connected) {
			this.connected = false;
			this.logger?.info("pettan との接続が切れました");
			this.setState(null);
			this.emit("disconnected");
		}
		if (this.running) {
			this.reconnectTimer = setTimeout(() => this.connect(), this.reconnectDelayMs);
		}
	}

	private clearHandshakeTimer(): void {
		if (this.handshakeTimer !== null) {
			clearTimeout(this.handshakeTimer);
			this.handshakeTimer = null;
		}
	}

	private logFailure(message: string): void {
		if (this.failureLogged) return;
		this.failureLogged = true;
		this.logger?.warn(message);
	}
}
