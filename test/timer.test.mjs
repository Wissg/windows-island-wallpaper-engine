import assert from "node:assert/strict";
import { test } from "node:test";
import { older } from "../plugins/wallpaper-engine/helper.js";
import { formatLeft, holdOf, plan, stepInterval } from "../plugins/wallpaper-engine/timer.js";

const NOW = 1_000_000_000;
const status = (change = {}) => ({
	engine: "running",
	library: { ok: true, remaining: 0 },
	current: { id: "1" },
	pending: [],
	...change,
});
const alarm = (name, left, every = null) => ({ name, due: NOW + left * 1000, every });
const go = (change, alarms = [], memo = { shown: "1", held: null }, minutes = 5) =>
	plan({ status: status(change), minutes, alarms, memo, now: NOW });

test("starts a countdown, and leaves a running one alone", () => {
	assert.deepEqual(go({}, [], {}).create, { next: { every: 300, delay: 300 } });
	const again = go({}, [alarm("next", 100, 300)]);
	assert.deepEqual([again.create, again.clear], [{}, []]);
});

test("pausing keeps the time left, resuming goes on from it", () => {
	const paused = go({ paused: true }, [alarm("next", 100, 300)]);
	assert.deepEqual(paused.clear, ["next"]);
	assert.equal(paused.memo.held, 100);
	assert.equal(go({ paused: true }, [], paused.memo).memo.held, 100);
	const resumed = go({}, [], paused.memo);
	assert.deepEqual(resumed.create.next, { every: 300, delay: 100 });
	assert.equal(resumed.memo.held, null);
	assert.equal(go({}, [], { shown: "1", held: 4 }).create.next.delay, 30, "the island's minimum");
});

test("another wallpaper starts a full countdown", () => {
	assert.deepEqual(go({ current: { id: "2" } }, [alarm("next", 100, 300)]).create.next, { every: 300 });
	assert.equal(go({ current: { id: "2" } }, [], { shown: "1", held: 40 }).create.next.delay, 300);
});

test("a new interval counts the time already waited", () => {
	assert.deepEqual(go({}, [alarm("next", 100, 300)], undefined, 10).create.next, { every: 600, delay: 400 });
	assert.deepEqual(go({}, [alarm("next", 100, 300)], undefined, 1).create.next, { every: 60, delay: 30 });
});

test("a fullscreen app only holds it back for a minute", () => {
	assert.equal(go({ deferred: true }, [alarm("next", 300, 300)]).create.next.delay, 60);
});

test("a missing drive or engine stops the countdown and is checked again", () => {
	const gone = go({ library: { ok: false, remaining: 0 } }, [alarm("next", 50, 300)]);
	assert.deepEqual(gone.clear, ["next"]);
	assert.deepEqual(gone.create, { check: { every: 120 } });
	assert.deepEqual(go({}, [alarm("check", 9, 120), alarm("next", 9, 300)]).clear, ["check"]);
	assert.equal(holdOf(status({ engine: "stopped", paused: true })), "engineStopped");
});

test("pending unsubscribes and unread wallpapers get one alarm each", () => {
	const change = { pending: [{ deadline: NOW + 60_000 }], library: { ok: true, remaining: 9 } };
	const next = alarm("next", 100, 300);
	assert.deepEqual(go(change, [next]).create, { commit: { delay: 61 }, scan: { delay: 30 } });
	assert.deepEqual(go(change, [next, alarm("commit", 5), alarm("scan", 5)]).create, {});
	assert.deepEqual(go({}, [next, alarm("commit", 5)]).clear, ["commit"]);
});

test("each screen: looking at another isn't a switch, and one kept doesn't stop the rest", () => {
	const screens = [{ id: "1" }, { id: "2" }];
	const memo = go({ screens }, [], {}).memo;
	const other = go({ screens, current: { id: "2" }, pinned: true, allPinned: false }, [alarm("next", 100, 300)], memo);
	assert.deepEqual([other.create, other.clear], [{}, []]);
	assert.deepEqual(go({ screens, allPinned: true }, [alarm("next", 100, 300)], memo).clear, ["next"]);
	const switched = go({ screens: [{ id: "1" }, { id: "3" }] }, [alarm("next", 100, 300)], memo);
	assert.deepEqual(switched.create.next, { every: 300 });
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
