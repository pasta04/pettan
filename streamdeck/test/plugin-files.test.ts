// Consistency of the files under com.pasta04.pettan.sdPlugin with the code.
import { existsSync, readFileSync } from "node:fs";
import { EventEmitter } from "node:events";
import path from "node:path";
import { describe, expect, it } from "vitest";

import { ACTION_ICON_NAMES, categorySvg, iconSvg, keySvg, pluginSvg } from "../src/icons";
import { AdjustAction } from "../src/actions/adjust";
import { AdjustDialAction } from "../src/actions/adjust-dial";
import { AdjustResetAction } from "../src/actions/adjust-reset";
import { AdjustSetAction } from "../src/actions/adjust-set";
import { AngleDialAction } from "../src/actions/angle-dial";
import { AutoAction } from "../src/actions/auto";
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
import type { ClientLike } from "../src/actions/base";

const ROOT = path.join(__dirname, "..");
const PLUGIN = path.join(ROOT, "com.pasta04.pettan.sdPlugin");
const manifest = JSON.parse(readFileSync(path.join(PLUGIN, "manifest.json"), "utf8"));

const KEYS = ["adjust", "adjust-set", "adjust-reset", "toggle", "rotate", "flip", "auto", "history", "tab", "close", "zoom", "compare", "tool", "export", "launch"];
const DIALS = ["adjust-dial", "angle-dial", "zoom-dial", "tab-dial"];

describe("manifest (spec 06 §2, §4)", () => {
	it("declares every action of spec 06 §4 with the right controller", () => {
		const actions = manifest.Actions as { UUID: string; Controllers: string[]; Encoder?: { layout: string } }[];
		expect(actions.map((a) => a.UUID)).toEqual([...KEYS, ...DIALS].map((n) => `com.pasta04.pettan.${n}`));
		for (const a of actions) {
			const name = a.UUID.replace("com.pasta04.pettan.", "");
			expect(a.Controllers).toEqual(DIALS.includes(name) ? ["Encoder"] : ["Keypad"]);
			if (DIALS.includes(name)) expect(a.Encoder?.layout).toBe(name === "tab-dial" ? "$A1" : "$B1");
		}
	});

	it("registers an action class for every manifest entry", () => {
		const client = Object.assign(new EventEmitter().setMaxListeners(0), { connected: false, state: null, execute: async () => ({}) });
		const instances = [
			AdjustAction, AdjustSetAction, AdjustResetAction, ToggleAction, RotateAction, FlipAction, AutoAction,
			HistoryAction, TabAction, CloseAction, ZoomAction, CompareAction, ToolAction, ExportAction, LaunchAction,
			AdjustDialAction, AngleDialAction, ZoomDialAction, TabDialAction,
		].map((C) => new C(client as unknown as ClientLike));
		expect(instances.map((a) => a.manifestId)).toEqual(manifest.Actions.map((a: { UUID: string }) => a.UUID));
	});

	it("references files that exist", () => {
		const images = (p: string) => existsSync(path.join(PLUGIN, `${p}.svg`)) || existsSync(path.join(PLUGIN, `${p}.png`));
		expect(existsSync(path.join(PLUGIN, "imgs/plugin/icon.png"))).toBe(true);
		expect(existsSync(path.join(PLUGIN, "imgs/plugin/icon@2x.png"))).toBe(true);
		expect(images(manifest.CategoryIcon)).toBe(true);
		for (const a of manifest.Actions) {
			expect(images(a.Icon)).toBe(true);
			for (const s of a.States) expect(images(s.Image)).toBe(true);
			if (a.PropertyInspectorPath !== undefined) expect(existsSync(path.join(PLUGIN, a.PropertyInspectorPath))).toBe(true);
		}
	});

	it("keeps versions in step (spec 06 §1, 07 §6)", () => {
		const pkg = JSON.parse(readFileSync(path.join(ROOT, "package.json"), "utf8"));
		const cargo = readFileSync(path.join(ROOT, "..", "Cargo.toml"), "utf8");
		const workspace = /\[workspace\.package\][\s\S]*?^version\s*=\s*"([^"]+)"/m.exec(cargo)?.[1];
		expect(manifest.Version).toMatch(/^\d+\.\d+\.\d+\.\d+$/);
		expect(manifest.Version.split(".").slice(0, 3).join(".")).toBe(workspace);
		expect(pkg.version).toBe(workspace);
	});
});

describe("icons (spec 06 §5.3)", () => {
	it("has an icon for every action", () => {
		expect([...ACTION_ICON_NAMES].sort()).toEqual([...KEYS, ...DIALS].sort());
	});

	it("files are generated from src/icons.ts (run `npm run icons` after changing it)", () => {
		const read = (p: string) => readFileSync(path.join(PLUGIN, "imgs", p), "utf8");
		for (const name of ACTION_ICON_NAMES) {
			expect(read(`actions/${name}/icon.svg`)).toBe(iconSvg(name));
			expect(read(`actions/${name}/key.svg`)).toBe(keySvg(name));
		}
		expect(read("plugin/category.svg")).toBe(categorySvg());
		expect(read("plugin/icon.svg")).toBe(pluginSvg());
	});
});
