// Events → commands for each action, with PettanClient mocked (spec 06 §7).
import { EventEmitter } from "node:events";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import { AdjustAction, REPEAT_DELAY_MS, REPEAT_INTERVAL_MS } from "../src/actions/adjust";
import { AdjustDialAction } from "../src/actions/adjust-dial";
import { AdjustResetAction } from "../src/actions/adjust-reset";
import { AdjustSetAction } from "../src/actions/adjust-set";
import { AngleDialAction } from "../src/actions/angle-dial";
import { AutoAction } from "../src/actions/auto";
import { DIM_OPACITY, type ClientLike, type FeedbackPayload } from "../src/actions/base";
import { CloseAction } from "../src/actions/close";
import { CompareAction } from "../src/actions/compare";
import { ExportAction } from "../src/actions/export";
import { FlipAction } from "../src/actions/flip";
import { HistoryAction } from "../src/actions/history";
import { LaunchAction } from "../src/actions/launch";
import { RotateAction } from "../src/actions/rotate";
import { TabAction } from "../src/actions/tab";
import { TabDialAction } from "../src/actions/tab-dial";
import { ToggleAction } from "../src/actions/toggle";
import { ToolAction } from "../src/actions/tool";
import { ZoomAction } from "../src/actions/zoom";
import { ZoomDialAction } from "../src/actions/zoom-dial";
import { ICONS } from "../src/icons";
import type { ActiveDocument, Command, State } from "../src/protocol";
import { DEFAULT_ADJUSTMENTS } from "./fixtures";

class FakeClient extends EventEmitter {
	connected = true;
	state: State | null = null;
	readonly commands: Command[] = [];
	fail = false;

	constructor() {
		super();
		this.setMaxListeners(0);
		this.setActive({});
	}

	execute = vi.fn(async (command: Command): Promise<unknown> => {
		this.commands.push(command);
		if (this.fail) throw new Error("failed");
		return {};
	});

	setActive(patch: Partial<ActiveDocument> | null): void {
		this.state = {
			document_count: patch === null ? 0 : 1,
			active:
				patch === null
					? null
					: {
							document_id: 1,
							title: "scan.jpg",
							dirty: false,
							width: 100,
							height: 100,
							angle: 0,
							zoom: 1,
							can_undo: true,
							can_redo: false,
							selected_layer_id: 1,
							adjustments: DEFAULT_ADJUSTMENTS,
							compare: false,
							tool: "move",
							...patch,
						},
		};
		this.emit("state", this.state);
	}

	disconnect(): void {
		this.connected = false;
		this.state = null;
		this.emit("state", null);
	}
}

class FakeAction {
	readonly images: string[] = [];
	readonly feedback: FeedbackPayload[] = [];
	readonly saved: object[] = [];
	alerts = 0;
	oks = 0;

	constructor(
		readonly id: string,
		private readonly kind: "key" | "dial" = "key",
	) {}

	isKey(): boolean {
		return this.kind === "key";
	}
	isDial(): boolean {
		return this.kind === "dial";
	}
	async setImage(image?: string): Promise<void> {
		this.images.push(image ?? "");
	}
	async setFeedback(payload: FeedbackPayload): Promise<void> {
		this.feedback.push(payload);
	}
	async setFeedbackLayout(): Promise<void> {}
	async setSettings(settings: object): Promise<void> {
		this.saved.push(settings);
	}
	async showAlert(): Promise<void> {
		this.alerts++;
	}
	async showOk(): Promise<void> {
		this.oks++;
	}
}

/** Builds an SDK-like event; the actions only read `action` and `payload`. */
// eslint-disable-next-line @typescript-eslint/no-explicit-any
function ev(action: FakeAction, settings: object = {}, extra: object = {}): any {
	return { action, payload: { settings, ...extra } };
}

let client: FakeClient;
beforeEach(() => {
	client = new FakeClient();
});
const asClient = (): ClientLike => client as unknown as ClientLike;
const flush = () => new Promise((r) => setImmediate(r));

/** Dial feedback as drawDial sends it: every item with an explicit opacity (spec 06 §5.2). */
function fb(payload: Record<string, string | number>, opacity = 1): FeedbackPayload {
	return {
		icon: { opacity },
		...Object.fromEntries(Object.entries(payload).map(([k, v]) => [k, { value: v, opacity }])),
	};
}

describe("key actions (spec 06 §4.1)", () => {
	it("adjust nudges by the step converted to internal units", async () => {
		const a = new AdjustAction(asClient());
		const key = new FakeAction("k1");
		await a.onWillAppear(ev(key, { param: "black_point" }));
		expect(key.saved).toEqual([{ param: "black_point", step: "5" }]);
		await a.onKeyDown(ev(key, { param: "black_point", step: "5" }));
		a.onKeyUp(ev(key));
		expect(client.commands).toEqual([{ type: "nudge_adjustment", param: "black_point", delta: 5 / 255 }]);
	});

	it("adjust uses step × 5 by default and accepts negative steps", async () => {
		const a = new AdjustAction(asClient());
		const key = new FakeAction("k1");
		await a.onWillAppear(ev(key, {}));
		expect(key.saved).toEqual([{ param: "exposure", step: "0.25" }]);
		await a.onDidReceiveSettings(ev(key, { param: "exposure", step: "-0.5" }));
		await a.onKeyDown(ev(key, { param: "exposure", step: "-0.5" }));
		a.onKeyUp(ev(key));
		expect(client.commands).toEqual([{ type: "nudge_adjustment", param: "exposure", delta: -0.5 }]);
	});

	it("adjust replaces the step when the parameter changes", async () => {
		const a = new AdjustAction(asClient());
		const key = new FakeAction("k1");
		await a.onWillAppear(ev(key, { param: "exposure", step: "1" }));
		await a.onDidReceiveSettings(ev(key, { param: "contrast", step: "1" }));
		expect(key.saved.at(-1)).toEqual({ param: "contrast", step: "5" });
		// Changing only the step keeps it.
		await a.onDidReceiveSettings(ev(key, { param: "contrast", step: "2" }));
		expect(key.saved.at(-1)).toEqual({ param: "contrast", step: "5" });
		await a.onKeyDown(ev(key, { param: "contrast", step: "2" }));
		a.onKeyUp(ev(key));
		expect(client.commands.at(-1)).toEqual({ type: "nudge_adjustment", param: "contrast", delta: 2 });
	});

	describe("adjust repeat while held", () => {
		beforeEach(() => vi.useFakeTimers());
		afterEach(() => vi.useRealTimers());

		it("repeats after 400 ms, every 80 ms, until released", async () => {
			const a = new AdjustAction(asClient());
			const key = new FakeAction("k1");
			await a.onWillAppear(ev(key, { param: "contrast", step: "5" }));
			await a.onKeyDown(ev(key, { param: "contrast", step: "5" }));
			expect(client.commands).toHaveLength(1);
			await vi.advanceTimersByTimeAsync(REPEAT_DELAY_MS - 1);
			expect(client.commands).toHaveLength(1);
			await vi.advanceTimersByTimeAsync(1 + REPEAT_INTERVAL_MS);
			expect(client.commands).toHaveLength(2);
			await vi.advanceTimersByTimeAsync(REPEAT_INTERVAL_MS * 3);
			expect(client.commands).toHaveLength(5);
			a.onKeyUp(ev(key));
			await vi.advanceTimersByTimeAsync(REPEAT_INTERVAL_MS * 10);
			expect(client.commands).toHaveLength(5);
		});

		it("does not repeat a short press", async () => {
			const a = new AdjustAction(asClient());
			const key = new FakeAction("k1");
			await a.onKeyDown(ev(key, { param: "contrast", step: "5" }));
			a.onKeyUp(ev(key));
			await vi.advanceTimersByTimeAsync(2000);
			expect(client.commands).toHaveLength(1);
		});

		it("stops repeating when a command fails", async () => {
			const a = new AdjustAction(asClient());
			const key = new FakeAction("k1");
			await a.onKeyDown(ev(key, { param: "contrast", step: "5" }));
			client.fail = true;
			await vi.advanceTimersByTimeAsync(REPEAT_DELAY_MS + REPEAT_INTERVAL_MS * 5);
			expect(client.commands).toHaveLength(2);
			expect(key.alerts).toBe(1);
		});
	});

	it("adjust-set sends nested values in internal units", async () => {
		const a = new AdjustSetAction(asClient());
		const key = new FakeAction("k1");
		await a.onKeyDown(ev(key, { param: "binarize.threshold", value: "100" }));
		await a.onKeyDown(ev(key, { param: "white_point", value: "200" }));
		expect(client.commands).toEqual([
			{ type: "set_adjustments", values: { binarize: { threshold: 100 } } },
			{ type: "set_adjustments", values: { white_point: 200 / 255 } },
		]);
	});

	it("adjust-reset resets one parameter or all", async () => {
		const a = new AdjustResetAction(asClient());
		const key = new FakeAction("k1");
		await a.onKeyDown(ev(key, { param: "binarize.radius" }));
		await a.onKeyDown(ev(key, { param: "all" }));
		await a.onKeyDown(ev(key, {}));
		expect(client.commands).toEqual([
			{ type: "reset_adjustments", params: ["binarize.radius"] },
			{ type: "reset_adjustments" },
			{ type: "reset_adjustments" },
		]);
	});

	it("toggle nudges by 1", async () => {
		const a = new ToggleAction(asClient());
		const key = new FakeAction("k1");
		await a.onKeyDown(ev(key, { param: "binarize.method" }));
		await a.onKeyDown(ev(key, { param: "contrast" })); // not allowed: falls back
		expect(client.commands).toEqual([
			{ type: "nudge_adjustment", param: "binarize.method", delta: 1 },
			{ type: "nudge_adjustment", param: "grayscale", delta: 1 },
		]);
	});

	it("rotate uses rotate_90 for quarter turns and nudge_angle otherwise", async () => {
		const a = new RotateAction(asClient());
		const key = new FakeAction("k1");
		for (const angle of ["90", "-90", "180", "0.5", "-2"]) await a.onKeyDown(ev(key, { angle }));
		expect(client.commands).toEqual([
			{ type: "rotate_90", direction: "cw" },
			{ type: "rotate_90", direction: "ccw" },
			{ type: "rotate_90", direction: "180" },
			{ type: "nudge_angle", delta: 0.5 },
			{ type: "nudge_angle", delta: -2 },
		]);
	});

	it("flip, history, tab, close, zoom, tool send their commands", async () => {
		const key = new FakeAction("k1");
		await new FlipAction(asClient()).onKeyDown(ev(key, { axis: "vertical" }));
		await new HistoryAction(asClient()).onKeyDown(ev(key, { direction: "redo" }));
		await new HistoryAction(asClient()).onKeyDown(ev(key, {}));
		await new TabAction(asClient()).onKeyDown(ev(key, { direction: "prev" }));
		await new CloseAction(asClient()).onKeyDown(ev(key, {}));
		await new ZoomAction(asClient()).onKeyDown(ev(key, { mode: "out" }));
		await new ToolAction(asClient()).onKeyDown(ev(key, { tool: "crop" }));
		await new ToolAction(asClient()).onKeyDown(ev(key, { tool: "hand" }));
		await new ToolAction(asClient()).onKeyDown(ev(key, { tool: "pan" }));
		expect(client.commands).toEqual([
			{ type: "flip", axis: "vertical" },
			{ type: "redo" },
			{ type: "undo" },
			{ type: "switch_tab", direction: "prev" },
			{ type: "close_document" },
			{ type: "set_zoom", mode: "out" },
			{ type: "set_tool", tool: "crop" },
			{ type: "set_tool", tool: "hand" },
			// Unknown values fall back to the default.
			{ type: "set_tool", tool: "move" },
		]);
	});

	it("auto maps kinds to commands and shows OK on success", async () => {
		const a = new AutoAction(asClient());
		const key = new FakeAction("k1");
		for (const kind of ["straighten", "extract", "trim", "levels", "white_balance", "threshold"]) {
			await a.onKeyDown(ev(key, { kind }));
		}
		expect(client.commands).toEqual([
			{ type: "auto_straighten" },
			{ type: "auto_extract" },
			{ type: "auto_trim" },
			{ type: "auto_adjust", kind: "levels" },
			{ type: "auto_adjust", kind: "white_balance" },
			{ type: "auto_adjust", kind: "threshold" },
		]);
		expect(key.oks).toBe(6);
		expect(key.alerts).toBe(0);
	});

	it("export sends export_quick and shows OK; failures alert", async () => {
		const a = new ExportAction(asClient());
		const key = new FakeAction("k1");
		await a.onKeyDown(ev(key, { format: "png", quality: 80 }));
		await a.onKeyDown(ev(key, {}));
		expect(client.commands).toEqual([
			{ type: "export_quick", format: "png", quality: 80 },
			{ type: "export_quick", format: "jpeg", quality: 92 },
		]);
		expect(key.oks).toBe(2);
		client.fail = true;
		await a.onKeyDown(ev(key, {}));
		expect(key.alerts).toBe(1);
		expect(key.oks).toBe(2);
	});

	it("compare holds while pressed, or toggles from the state", async () => {
		const a = new CompareAction(asClient());
		const key = new FakeAction("k1");
		await a.onKeyDown(ev(key, { behavior: "hold" }));
		await a.onKeyUp(ev(key, { behavior: "hold" }));
		client.setActive({ compare: true });
		await a.onKeyDown(ev(key, { behavior: "toggle" }));
		await a.onKeyUp(ev(key, { behavior: "toggle" }));
		expect(client.commands).toEqual([
			{ type: "set_compare", on: true },
			{ type: "set_compare", on: false },
			{ type: "set_compare", on: false },
		]);
	});

	it("alerts without sending when not connected", async () => {
		client.disconnect();
		const key = new FakeAction("k1");
		await new FlipAction(asClient()).onKeyDown(ev(key, {}));
		await new AdjustAction(asClient()).onKeyDown(ev(key, {}));
		expect(client.commands).toEqual([]);
		expect(key.alerts).toBe(2);
	});

	it("alerts on failure (e.g. closing an unsaved tab)", async () => {
		client.fail = true;
		const key = new FakeAction("k1");
		await new CloseAction(asClient()).onKeyDown(ev(key, {}));
		expect(key.alerts).toBe(1);
	});

	it("launch starts pettan only when it is not running", async () => {
		const spawner = vi.fn(async () => undefined);
		const a = new LaunchAction(asClient(), spawner);
		const key = new FakeAction("k1");
		await a.onKeyDown(ev(key, { path: "C:\\pettan\\pettan.exe" }));
		expect(spawner).not.toHaveBeenCalled();

		client.disconnect();
		await a.onKeyDown(ev(key, { path: "C:\\pettan\\pettan.exe" }));
		expect(spawner).toHaveBeenCalledWith("C:\\pettan\\pettan.exe");

		await a.onKeyDown(ev(key, { path: "" }));
		expect(key.alerts).toBe(1);

		spawner.mockRejectedValueOnce(new Error("ENOENT"));
		await a.onKeyDown(ev(key, { path: "C:\\missing.exe" }));
		expect(key.alerts).toBe(2);
		expect(client.commands).toEqual([]);
	});
});

describe("key images follow the state (spec 06 §5.1)", () => {
	const decode = (url: string | undefined) => decodeURIComponent((url ?? "").replace(/^data:image\/svg\+xml;charset=utf8,/, ""));

	it("draws the value and redraws only on change", async () => {
		const a = new AdjustAction(asClient());
		const key = new FakeAction("k1");
		await a.onWillAppear(ev(key, { param: "contrast", step: "5" }));
		expect(decode(key.images[0])).toContain(">0</text>");
		expect(decode(key.images[0])).toContain('fill="#ffffff"');

		client.setActive({ adjustments: { ...DEFAULT_ADJUSTMENTS, contrast: 20 } });
		await flush();
		expect(key.images).toHaveLength(2);
		expect(decode(key.images[1])).toContain(">20</text>");
		expect(decode(key.images[1])).toContain('fill="#4c9aff"');

		// Same value again: no new setImage.
		client.setActive({ adjustments: { ...DEFAULT_ADJUSTMENTS, contrast: 20 }, zoom: 2 });
		await flush();
		expect(key.images).toHaveLength(2);
	});

	it("dims keys when disconnected and stops updating after disappearing", async () => {
		const a = new FlipAction(asClient());
		const key = new FakeAction("k1");
		await a.onWillAppear(ev(key, {}));
		client.disconnect();
		await flush();
		expect(decode(key.images.at(-1))).toContain('opacity="0.35"');
		a.onWillDisappear(ev(key));
		client.connected = true;
		client.setActive({});
		await flush();
		expect(key.images).toHaveLength(2);
	});

	it("dims history when there is nothing to undo / redo", async () => {
		const a = new HistoryAction(asClient());
		const undo = new FakeAction("k1");
		const redo = new FakeAction("k2");
		await a.onWillAppear(ev(undo, { direction: "undo" }));
		await a.onWillAppear(ev(redo, { direction: "redo" }));
		expect(decode(undo.images[0])).not.toContain("opacity");
		expect(decode(redo.images[0])).toContain('opacity="0.35"');
	});

	it("highlights the current tool and shows the zoom", async () => {
		const tool = new ToolAction(asClient());
		const zoom = new ZoomAction(asClient());
		const crop = new FakeAction("k1");
		const fit = new FakeAction("k2");
		await tool.onWillAppear(ev(crop, { tool: "crop" }));
		await zoom.onWillAppear(ev(fit, { mode: "fit" }));
		expect(decode(crop.images[0])).toContain('fill="#000000"');
		client.setActive({ tool: "crop", zoom: 0.25 });
		await flush();
		expect(decode(crop.images.at(-1))).toContain('fill="#4c9aff"');
		expect(decode(fit.images.at(-1))).toContain(">25%</text>");
	});

	it("tool keys show the icon of the chosen tool (#23)", async () => {
		const tool = new ToolAction(asClient());
		for (const name of ["hand", "move", "crop", "straighten"] as const) {
			const key = new FakeAction(name);
			await tool.onWillAppear(ev(key, { tool: name }));
			expect(decode(key.images[0])).toContain(ICONS[`tool-${name}`]);
		}
		// Changing the setting redraws with the new tool's icon.
		const key = new FakeAction("k");
		await tool.onWillAppear(ev(key, { tool: "crop" }));
		await tool.onDidReceiveSettings(ev(key, { tool: "hand" }));
		expect(decode(key.images.at(-1))).toContain(ICONS["tool-hand"]);
		// Unknown settings fall back to the default tool and its icon.
		const other = new FakeAction("k2");
		await tool.onWillAppear(ev(other, { tool: "pan" }));
		expect(decode(other.images[0])).toContain(ICONS["tool-move"]);
	});
});

describe("dial actions (spec 06 §4.2, §5.2)", () => {
	it("adjust-dial turns all ticks into one command and resets on press / touch", async () => {
		const a = new AdjustDialAction(asClient());
		const dial = new FakeAction("d1", "dial");
		await a.onWillAppear(ev(dial, { param: "black_point" }));
		expect(dial.saved).toEqual([{ param: "black_point", step: "1" }]);
		await a.onDialRotate(ev(dial, { param: "black_point", step: "1" }, { ticks: 3 }));
		await a.onDialDown(ev(dial, {}));
		await a.onTouchTap(ev(dial, {}));
		expect(client.commands).toEqual([
			{ type: "nudge_adjustment", param: "black_point", delta: 3 / 255 },
			{ type: "reset_adjustments", params: ["black_point"] },
			{ type: "reset_adjustments", params: ["black_point"] },
		]);
	});

	it("adjust-dial shows name, value and bar", async () => {
		const a = new AdjustDialAction(asClient());
		const dial = new FakeAction("d1", "dial");
		client.setActive({ adjustments: { ...DEFAULT_ADJUSTMENTS, contrast: 50 } });
		await a.onWillAppear(ev(dial, { param: "contrast" }));
		expect(dial.feedback.at(-1)).toEqual(fb({ title: "コントラスト", value: "50", indicator: 75 }));
		client.disconnect();
		await flush();
		expect(dial.feedback.at(-1)).toEqual(fb({ title: "コントラスト", value: "—", indicator: 0 }, DIM_OPACITY));
	});

	it("dims the dial icon with the rest and brightens it again (#15)", async () => {
		const a = new TabDialAction(asClient());
		const dial = new FakeAction("d1", "dial");
		await a.onWillAppear(ev(dial, {}));
		expect(dial.feedback.at(-1)?.icon).toEqual({ opacity: 1 });
		client.setActive(null);
		await flush();
		// Only the opacity: the icon keeps the image Stream Deck shows for the action.
		expect(dial.feedback.at(-1)?.icon).toEqual({ opacity: DIM_OPACITY });
		client.setActive({});
		await flush();
		expect(dial.feedback.at(-1)?.icon).toEqual({ opacity: 1 });
	});

	it("angle-dial nudges, resets and straightens", async () => {
		const a = new AngleDialAction(asClient());
		const dial = new FakeAction("d1", "dial");
		client.setActive({ angle: -1.3 });
		await a.onWillAppear(ev(dial, {}));
		expect(dial.feedback.at(-1)).toEqual(fb({ title: "角度", value: "-1.30°", indicator: ((-1.3 + 45) / 90) * 100 }));
		await a.onDialRotate(ev(dial, {}, { ticks: -2 }));
		await a.onDialDown(ev(dial, {}));
		await a.onTouchTap(ev(dial, {}));
		expect(client.commands).toEqual([
			{ type: "nudge_angle", delta: -0.2 },
			{ type: "reset_angle" },
			{ type: "auto_straighten" },
		]);
	});

	it("zoom-dial nudges, fits and shows 100%", async () => {
		const a = new ZoomDialAction(asClient());
		const dial = new FakeAction("d1", "dial");
		client.setActive({ zoom: 0.25 });
		await a.onWillAppear(ev(dial, {}));
		expect(dial.feedback.at(-1)).toMatchObject(fb({ title: "ズーム", value: "25%" }));
		await a.onDialRotate(ev(dial, {}, { ticks: 2 }));
		await a.onDialDown(ev(dial, {}));
		await a.onTouchTap(ev(dial, {}));
		expect(client.commands).toEqual([
			{ type: "nudge_zoom", steps: 2 },
			{ type: "set_zoom", mode: "fit" },
			{ type: "set_zoom", mode: "actual" },
		]);
	});

	it("tab-dial sends one switch_tab per tick without waiting", async () => {
		const a = new TabDialAction(asClient());
		const dial = new FakeAction("d1", "dial");
		await a.onWillAppear(ev(dial, {}));
		expect(dial.feedback.at(-1)).toEqual(fb({ title: "タブ", value: "scan.jpg" }));
		let inFlight = 0;
		let maxInFlight = 0;
		client.execute.mockImplementation(async (command: Command) => {
			client.commands.push(command);
			maxInFlight = Math.max(maxInFlight, ++inFlight);
			await flush();
			inFlight--;
			return {};
		});
		await a.onDialRotate(ev(dial, {}, { ticks: -3 }));
		expect(client.commands).toEqual(Array(3).fill({ type: "switch_tab", direction: "prev" }));
		expect(maxInFlight).toBe(3);
	});

	it("tab-dial alerts once when not connected", async () => {
		client.disconnect();
		const a = new TabDialAction(asClient());
		const dial = new FakeAction("d1", "dial");
		await a.onDialRotate(ev(dial, {}, { ticks: 4 }));
		expect(dial.alerts).toBe(1);
		expect(client.commands).toEqual([]);
	});
});
