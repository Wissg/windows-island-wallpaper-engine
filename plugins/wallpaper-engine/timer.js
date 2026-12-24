// When things happen. Pure functions: the background carries out what `plan`
// returns, and the tests need no island.

/** The island's shortest alarm, in seconds. */
export const MIN_DELAY = 30;
/** How soon to try again when a fullscreen app held a switch back. */
const DEFERRED = 60;
/** How often to look whether Wallpaper Engine (or the drive) is back. */
const CHECK = 120;

const clamp = (n, min, max) => Math.min(max, Math.max(min, Math.round(n)));

/** Why the countdown stands still, or `null`. */
export function holdOf(status) {
	if (status.engine === "missing") return "engineMissing";
	if (status.engine === "stopped") return "engineStopped";
	if (!status.library.ok) return "libraryMissing";
	// With a wallpaper per screen, the others go on.
	if (status.allPinned ?? status.pinned) return "pinned";
	if (status.paused) return "paused";
	return null;
}

/**
 * The alarms to create and clear.
 *
 * `memo` is what to remember for the next time: `shown`, the wallpaper the
 * running countdown belongs to, and `held`, the seconds left when it stopped.
 */
export function plan({ status, minutes, alarms, memo, now }) {
	const create = {};
	const clear = [];
	const by = Object.fromEntries(alarms.map((a) => [a.name, a]));
	const every = minutes * 60;
	const next = by.next;
	// All of them, so that looking at another screen isn't a switch.
	const shown = status.screens?.map((s) => s.id).join() ?? status.current?.id ?? null;
	const switched = memo.shown !== undefined && memo.shown !== shown;
	const left = next && (next.due - now) / 1000;
	let held = memo.held ?? null;

	const hold = holdOf(status);
	if (switched) held = null;
	if (hold) {
		if (next) {
			if (!switched) held = clamp(left, 1, every);
			clear.push("next");
		}
	} else if (!next) {
		create.next = { every, delay: clamp(held ?? every, MIN_DELAY, every) };
		held = null;
	} else if (status.deferred) {
		create.next = { every, delay: Math.min(DEFERRED, every) };
	} else if (switched) {
		create.next = { every };
	} else if (next.every !== every) {
		// The time already waited still counts.
		create.next = { every, delay: clamp(every - Math.max(0, next.every - left), MIN_DELAY, every) };
	}

	const once = (name, wanted, options) => {
		if (wanted && !by[name]) create[name] = options;
		else if (!wanted && by[name]) clear.push(name);
	};
	const deadline = Math.min(...status.pending.map((p) => p.deadline));
	once("commit", status.pending.length > 0, { delay: Math.max(MIN_DELAY, Math.ceil((deadline - now) / 1000) + 1) });
	once("scan", status.library.ok && status.library.remaining > 0, { delay: MIN_DELAY });
	once("check", status.engine !== "running" || !status.library.ok, { every: CHECK });
	return { create, clear, memo: { shown, held } };
}

/** "4:07", "1:02:30". */
export function formatLeft(ms) {
	const seconds = Math.max(0, Math.ceil(ms / 1000));
	const hours = Math.floor(seconds / 3600);
	const minutes = Math.floor((seconds % 3600) / 60);
	const pad = (n) => String(n).padStart(2, "0");
	return hours ? `${hours}:${pad(minutes)}:${pad(seconds % 60)}` : `${minutes}:${pad(seconds % 60)}`;
}

/** The next interval up or down: by 1 minute up to 10, then by 5, from an hour by 10. */
export function stepInterval(minutes, up) {
	const edge = up ? minutes : minutes - 1;
	const step = edge < 10 ? 1 : edge < 60 ? 5 : 10;
	const next = up ? (Math.floor(minutes / step) + 1) * step : (Math.ceil(minutes / step) - 1) * step;
	return Math.min(120, Math.max(1, next));
}
