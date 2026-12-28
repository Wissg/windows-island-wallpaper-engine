// The panel's side of the timer. The backend sets the alarms
// (`backend/src/timer.rs`).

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

/** What is left, "4:07" or "1:02:30": 0:00 only when nothing is. */
export const formatLeft = (ms) => format(Math.ceil(ms / 1000));

/** A moment in a video. */
export const formatTime = (ms) => format(Math.floor(ms / 1000));

function format(time) {
	const seconds = Math.max(0, time);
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
