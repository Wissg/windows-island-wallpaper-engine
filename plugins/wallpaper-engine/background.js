// On demand: the island starts this page when an alarm fires, a shortcut is
// pressed or the panel did something, and stops it a few seconds later.
// Nothing of ours stays in memory between two wallpapers.
import { run, share, shared } from "./helper.js";
import { plan } from "./timer.js";

await island.ready;

const ACCENT = "#7cc4ff";
const fresh = island.state.get() === null;

// ── The timer ──────────────────────────────────────────────────────────────

let arranging = Promise.resolve();
let arranged = "";

/** Brings the alarms in line with the latest status and settings. */
function arrange() {
	arranging = arranging.then(async () => {
		const { status, memo = {} } = shared();
		if (!status) {
			const alarms = await island.alarms.list();
			if (!alarms.some((a) => a.name === "check")) await island.alarms.create("check", { every: 120 });
			return;
		}
		const minutes = island.settings.get("interval");
		const key = `${status.at}:${minutes}`;
		if (key === arranged) return;
		arranged = key;
		const todo = plan({ status, minutes, alarms: await island.alarms.list(), memo, now: Date.now() });
		for (const name of todo.clear) await island.alarms.clear(name);
		for (const [name, options] of Object.entries(todo.create)) await island.alarms.create(name, options);
		if (JSON.stringify(todo.memo) !== JSON.stringify(memo)) await share({ memo: todo.memo });
	}).catch((e) => console.error("[wallpaper-engine]", e));
}

// ── What the closed island shows ───────────────────────────────────────────

/** `{ key, title, text, undo }`; texts are already translated. */
function render() {
	const { alert } = shared();
	island.setView("main", {
		active: false,
		accent: ACCENT,
		activityKey: alert?.key,
		alert: alert
			? {
					title: { text: alert.title, bold: true },
					text: alert.text || undefined,
					icon: "icon.svg",
					actions: alert.undo ? [{ id: "undo", label: island.t("action.undo"), primary: true }] : [],
				}
			: undefined,
	});
}

const announce = (title, text = "", undo = false) =>
	share({ alert: { key: `alert:${Date.now()}`, title: island.t(title), text, undo } });

/** Says what a shortcut did: the panel isn't there to show it. */
function report(command, status) {
	if (!status) return announce(`helper.${shared().error}`);
	const title = status.current?.title ?? "";
	const last = status.pending.at(-1);
	if (command === "unsubscribe" && last) return announce("alert.unsubscribe", last.title, true);
	if (status.notice) return announce(`notice.${status.notice.key}`);
	switch (command) {
		case "favorite":
			return announce(status.current?.favorite ? "alert.favorite" : "alert.unfavorite", title);
		case "pause":
			return announce(status.paused ? "alert.paused" : "alert.resumed");
		case "pin":
			return announce(status.pinned ? "alert.pinned" : "alert.unpinned", title);
		case "mute":
			return announce(status.muted ? "alert.muted" : "alert.unmuted");
		case "icons":
			return announce(status.iconsHidden ? "alert.iconsHidden" : "alert.iconsShown");
		case "discreet":
			return announce(status.discreet ? "alert.discreet" : "alert.undiscreet");
		case "undo":
			return announce("alert.undone", title);
	}
}

// ── Events ─────────────────────────────────────────────────────────────────

island.state.subscribe(() => {
	arrange();
	render();
});
island.settings.subscribe(() => void run("sync"));
island.onLocaleChange(render);

island.onShortcut(async (command) => report(command, await run(command)));

// Alerts came with SDK 1.3; older islands open the panel instead.
island.onAlertAction?.(async ({ action }) => {
	if (action === "undo") report("undo", await run("undo"));
});

island.onAlarm(async (name) => {
	if (name === "next") {
		await run("next");
	} else if (name === "commit") {
		const status = await run("commit");
		if (status?.notice?.error) report("commit", status);
	} else {
		await run("sync");
	}
});

if (fresh) {
	const status = await run("start");
	arrange();
	// The island was closed before the undo time was over: offer it again.
	const last = status?.pending.at(-1);
	if (last) announce("alert.unsubscribe", last.title, true);
}
