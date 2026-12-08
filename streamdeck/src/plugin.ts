import streamDeck from "@elgato/streamdeck";

import { version } from "../package.json";
import { AdjustAction } from "./actions/adjust";
import { AdjustDialAction } from "./actions/adjust-dial";
import { AdjustResetAction } from "./actions/adjust-reset";
import { AdjustSetAction } from "./actions/adjust-set";
import { AngleDialAction } from "./actions/angle-dial";
import { AutoAction } from "./actions/auto";
import { CloseAction } from "./actions/close";
import { CompareAction } from "./actions/compare";
import { ExportAction } from "./actions/export";
import { FlipAction } from "./actions/flip";
import { HistoryAction } from "./actions/history";
import { LaunchAction } from "./actions/launch";
import { RotateAction } from "./actions/rotate";
import { TabAction } from "./actions/tab";
import { TabDialAction } from "./actions/tab-dial";
import { ToggleAction } from "./actions/toggle";
import { ToolAction } from "./actions/tool";
import { ZoomAction } from "./actions/zoom";
import { ZoomDialAction } from "./actions/zoom-dial";
import { PettanClient } from "./pettan-client";

const client = new PettanClient({ version, logger: streamDeck.logger.createScope("pettan") });

for (const action of [
	new AdjustAction(client),
	new AdjustSetAction(client),
	new AdjustResetAction(client),
	new ToggleAction(client),
	new RotateAction(client),
	new FlipAction(client),
	new AutoAction(client),
	new HistoryAction(client),
	new TabAction(client),
	new CloseAction(client),
	new ZoomAction(client),
	new CompareAction(client),
	new ToolAction(client),
	new ExportAction(client),
	new LaunchAction(client),
	new AdjustDialAction(client),
	new AngleDialAction(client),
	new ZoomDialAction(client),
	new TabDialAction(client),
]) {
	streamDeck.actions.registerAction(action);
}

await streamDeck.connect();
// Connect to pettan only after Stream Deck is connected, so the first state can be drawn at once.
client.start();
