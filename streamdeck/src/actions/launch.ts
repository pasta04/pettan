import { action, type KeyDownEvent } from "@elgato/streamdeck";
import { spawn } from "node:child_process";

import { PettanAction, type ActionHandle, type ClientLike } from "./base";

export type LaunchSettings = { path: string };

/** Starts a detached process; returns a promise that settles once it started or failed. */
export type Spawner = (path: string) => Promise<void>;

export const spawnDetached: Spawner = (path) =>
	new Promise((resolve, reject) => {
		const child = spawn(path, [], { detached: true, stdio: "ignore", windowsHide: false });
		child.once("error", reject);
		child.once("spawn", () => {
			child.unref();
			resolve();
		});
	});

/**
 * `launch`: the only action that starts pettan (spec 06 §3). Does nothing when pettan is
 * already running (connected).
 */
@action({ UUID: "com.pasta04.pettan.launch" })
export class LaunchAction extends PettanAction<LaunchSettings> {
	constructor(
		client: ClientLike,
		private readonly spawner: Spawner = spawnDetached,
	) {
		super(client);
	}

	protected withDefaults(settings: Partial<LaunchSettings>): LaunchSettings {
		return { path: typeof settings.path === "string" ? settings.path : "" };
	}

	protected async render(action: ActionHandle<LaunchSettings>): Promise<void> {
		// Always drawn at full opacity: this key is meant for when pettan is not running.
		await this.drawKey(action, { icon: "launch" });
	}

	override async onKeyDown(ev: KeyDownEvent<LaunchSettings>): Promise<void> {
		const action = ev.action as unknown as ActionHandle<LaunchSettings>;
		if (this.client.connected) return;
		const { path } = this.settingsOf(action, ev.payload.settings);
		if (path.trim() === "") {
			await action.showAlert();
			return;
		}
		try {
			await this.spawner(path);
		} catch {
			await action.showAlert();
		}
	}
}
