import assert from "node:assert/strict";
import { test } from "node:test";
import { older } from "../plugins/wallpaper-engine/helper.js";
import { applies, formatNumber, fromHsv, positionOf, toHsv } from "../plugins/wallpaper-engine/settings.js";
import { formatLeft, formatTime, holdOf, stepInterval } from "../plugins/wallpaper-engine/timer.js";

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

test("knows which settings apply", () => {
	const values = { clock: true, size: 2, mode: "1", off: false };
	const all = {
		"": true,
		"clock.value": true,
		"clock.value == true && size.value > 1": true,
		"(off.value || size.value <= 1) && clock.value": false,
		"mode.value == 1": true,
		"mode.value != '1'": false,
		"!off.value": true,
		"unknown.value == true": false,
		"off.value && clock.value || clock.value": true,
		// Written wrong: better one too many than one that's missing.
		"off.value ==": true,
		"(off.value": true,
		"off.value clock.value": true,
		"constructor.value": false,
	};
	for (const [condition, expected] of Object.entries(all)) assert.equal(applies(condition, values), expected, condition);
});

test("converts colors there and back", () => {
	assert.deepEqual(toHsv("1 0 0"), [0, 100, 100]);
	assert.deepEqual(toHsv("0 0 0"), [0, 0, 0]);
	assert.equal(fromHsv([120, 100, 50]), "0 0.5 0");
	for (const hsv of [[200, 40, 80], [359, 90, 30], [60, 10, 100]]) assert.deepEqual(toHsv(fromHsv(hsv)), hsv);
});

test("follows a video by the clock", () => {
	const video = { position: 9000, duration: 10_000, rate: 200 };
	assert.equal(positionOf(video, 1000, 1250), 9500);
	assert.equal(positionOf(video, 1000, 2000), 1000, "it starts over");
	assert.equal(positionOf(undefined, 0, 0), 0);
	assert.deepEqual([formatTime(61_900), formatNumber(0.30000000000000004, 0.1), formatNumber(50, 1)], ["1:01", "0.3", "50"]);
});
