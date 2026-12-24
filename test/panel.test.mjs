import assert from "node:assert/strict";
import { test } from "node:test";
import { older } from "../plugins/wallpaper-engine/helper.js";
import { formatLeft, holdOf, stepInterval } from "../plugins/wallpaper-engine/timer.js";

test("says why the countdown stands still", () => {
	const status = (change) => ({ engine: "running", library: { ok: true }, ...change });
	assert.equal(holdOf(status()), null);
	assert.equal(holdOf(status({ engine: "stopped", paused: true })), "engineStopped");
	assert.equal(holdOf(status({ library: { ok: false } })), "libraryMissing");
	assert.equal(holdOf(status({ pinned: true, allPinned: false })), null, "the other screens go on");
	assert.equal(holdOf(status({ pinned: true })), "pinned");
});

test("compares helper versions", () => {
	assert.deepEqual([older("0.1.0", "0.2.0"), older("0.2.0", "0.2.0"), older("0.10.0", "0.2.0")], [true, false, false]);
	assert.equal(older("0.1.0", undefined), false);
});

test("formats and steps", () => {
	assert.deepEqual([formatLeft(247_000), formatLeft(3_750_000), formatLeft(-5)], ["4:07", "1:02:30", "0:00"]);
	assert.deepEqual([stepInterval(5, true), stepInterval(10, true), stepInterval(10, false)], [6, 15, 9]);
	assert.deepEqual([stepInterval(120, true), stepInterval(1, false)], [120, 1]);
});
