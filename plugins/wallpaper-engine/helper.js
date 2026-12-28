// Runs the helper program for the panel (the backend has its own, in Rust): one short-lived process per command. It answers by
// writing `status.json`, which names the requests it has carried out.

const DIR = "$LOCALAPPDATA/WallpaperIsland";
const EXE = `${DIR}/wallpaper-island.exe`;
const TIMEOUT = 40_000;
/** Commands that came after the first helper. The plugin updates by itself, the helper doesn't. */
const SINCE = { locate: "0.2.0", favorites: "0.3.0", thumbs: "0.3.0", discreet: "0.3.0", screen: "0.3.0", remove: "0.3.0",
	seek: "0.5.0", settings: "0.5.0", set: "0.5.0", restore: "0.5.0" };
/** The helper this plugin was made with: an older one works, but should be updated. */
export const HELPER = "0.5.1";

const sleep = (ms) => new Promise((resolve) => setTimeout(resolve, ms));
let queue = Promise.resolve();

/** Shared with the backend (`backend/src/app.rs`): `{ status, error, memo, alert }`. */
export const shared = () => island.state.get() ?? {};
export const share = (change) => island.state.set({ ...shared(), ...change });

/**
 * Runs `command` after the ones before it. Resolves to the new status, already
 * shared with the other pages, or to `null` when the helper isn't there.
 * `value`: an object, for the commands that take one.
 */
export function run(command, value) {
	const job = queue.then(async () => {
		const known = shared().status;
		if (known && older(known.version, SINCE[command.split(":")[0]])) return { ...known, notice: { key: "outdated", error: true } };
		try {
			const status = await launch(command, value);
			await share({ status, error: null });
			// Favorites changed here, or it's time to look for changes on Steam.
			if (status.steam?.due && command !== "favorites") void run("favorites");
			// Unsubscribes that waited for Steam to open.
			if (status.steam?.retry && command !== "commit") void run("commit");
			return status;
		} catch (e) {
			console.warn("[wallpaper-engine]", e);
			await share({ error: /isn't installed/.test(e.message) ? "missing" : "failed" });
			return null;
		}
	});
	queue = job.catch(() => {});
	return job;
}

/** Whether version `a` comes before `b`. */
export function older(a, b) {
	if (!b) return false;
	return a.localeCompare(b, "en", { numeric: true }) < 0;
}

async function launch(command, value) {
	const request = `${Date.now().toString(36)}-${Math.random().toString(36).slice(2, 8)}`;
	const args = [command, "--request", request, "--options", JSON.stringify(island.settings.all())];
	if (value) args.push("--value", JSON.stringify(value));
	const end = Date.now() + TIMEOUT;
	// `false`: it's still busy with another page's command.
	while (!(await island.apps.launch(EXE, { args, quiet: true }))) {
		if (Date.now() > end) throw new Error("the helper is stuck");
		await sleep(80);
	}
	for (let wait = 40; Date.now() < end; wait = Math.min(300, wait * 1.3)) {
		await sleep(wait);
		try {
			const status = JSON.parse(await island.fs.readText(`${DIR}/status.json`));
			if (status.requests.includes(request)) return status;
		} catch {
			// Not written yet.
		}
	}
	throw new Error("the helper didn't answer");
}

/** Small pictures for the lists: `data:` URLs by wallpaper id. */
export const readThumbs = () =>
	island.fs.readText(`${DIR}/thumbs.json`).then(JSON.parse).catch(() => ({}));

/** The current wallpaper's picture, as a `data:` URL, or "". */
export const readPreview = () => island.fs.readText(`${DIR}/preview.txt`).catch(() => "");
