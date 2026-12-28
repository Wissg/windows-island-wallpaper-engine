// Draws the shared status and sends commands. The countdown only ticks while
// this page is open.
import { HELPER, older, readPreview, readThumbs, run, shared } from "./helper.js";
import { applies, formatNumber, fromHsv, positionOf, toCss, toHsv } from "./settings.js";
import { formatLeft, formatTime, holdOf, stepInterval } from "./timer.js";

await island.ready;

const HELPER_PAGE = "https://github.com/Wissg/windows-island-wallpaper-engine#install";
const HELPER_FILE = "https://github.com/Wissg/windows-island-wallpaper-engine/releases/latest/download/wallpaper-island.exe";
const $ = (id) => document.getElementById(id);
const t = island.t;

const ICONS = {
	previous: '<path d="M19 5 9 12l10 7zM5 5v14"/>',
	pause: '<path d="M9 5v14M15 5v14"/>',
	resume: '<path d="m7 4 13 8-13 8z"/>',
	skip: '<path d="m5 5 10 7-10 7zM19 5v14"/>',
	favorite: '<path d="m12 3 2.8 5.7 6.2.9-4.5 4.4 1 6.2-5.5-2.9-5.5 2.9 1-6.2L3 9.6l6.2-.9z"/>',
	pin: '<path d="M12 16v5M8 3h8l-1 7 3 3v3H6v-3l3-3z"/>',
	mute: '<path d="M11 5 6 9H3v6h3l5 4zM16 9l5 6M21 9l-5 6"/>',
	icons: '<path d="M4 4h6v6H4zM14 4h6v6h-6zM4 14h6v6H4zM14 14l6 6M20 14l-6 6"/>',
	locate: '<path d="M3 7a2 2 0 0 1 2-2h4l2 2.5h8a2 2 0 0 1 2 2V17a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2z"/>',
	lists: '<path d="M4 6h16M4 12h16M4 18h10"/>',
	unsubscribe: '<path d="M4 7h16M9 7V4h6v3M6 7l1 13h10l1-13M10 11v5M14 11v5"/>',
	settings: '<path d="M4 7h9M17 7h3M4 17h3M11 17h9"/><circle cx="15" cy="7" r="2"/><circle cx="9" cy="17" r="2"/>',
	tools: '<path d="M5 12h.01M12 12h.01M19 12h.01" stroke-width="3.5"/>',
	eye: '<path d="M2 12s4-7 10-7 10 7 10 7-4 7-10 7S2 12 2 12z"/><circle cx="12" cy="12" r="3"/>',
	eyeOff: '<path d="M4 4l16 16M9.5 5.3A10 10 0 0 1 12 5c6 0 10 7 10 7a17 17 0 0 1-3 3.7M6 7.5A17 17 0 0 0 2 12s4 7 10 7a10 10 0 0 0 4-.9M10 10a3 3 0 0 0 4 4"/>',
	each: '<path d="M3 5h8v9H3zM13 5h8v9h-8zM6 19h2M16 19h2"/>',
	favorites: '<path d="M20 11a8 8 0 0 0-14-4L4 9M4 4v5h5M4 13a8 8 0 0 0 14 4l2-2M20 20v-5h-5"/>',
	back: '<path d="m15 5-7 7 7 7"/>',
};

function icon(button, name, label) {
	button.innerHTML = `<svg viewBox="0 0 24 24" aria-hidden="true">${ICONS[name]}</svg>`;
	button.title = label;
	button.setAttribute("aria-label", label);
}

// ── Building the page ──────────────────────────────────────────────────────

const buttons = {};
/** Buttons that open a page instead of sending a command. */
const PAGES = { lists: "favorites", settings: "settings", tools: "tools" };
function build(name, className, parent) {
	const button = document.createElement("button");
	button.className = className;
	button.onclick = () => (PAGES[name] ? open(PAGES[name]) : press(name));
	parent.append(button);
	buttons[name] = button;
}
// What moves through the wallpapers, then what is about this one.
for (const group of [
	["previous", "pause", "skip"],
	["favorite", "pin", "settings", "unsubscribe", "tools"],
]) {
	const part = document.createElement("div");
	for (const name of group) build(name, name === "unsubscribe" ? "icon danger" : "icon", part);
	$("buttons").append(part);
}
for (const name of ["mute", "icons", "locate", "lists"]) build(name, "tile", $("tiles"));
$("undo").onclick = $("undo-row").onclick = () => press("undo");
$("discreet").onclick = () => press("discreet");
$("update").onclick = () => island.openUrl(HELPER_FILE);
$("again").onclick = () => press("sync");
$("get").onclick = () => island.openUrl(HELPER_PAGE);
$("favorites").onclick = () => press("favorites");
for (const back of document.querySelectorAll(".back")) back.onclick = () => open(null);
$("restore").onclick = async () => {
	unsent = {};
	fillOptions((await run("restore"))?.settings);
};
for (const tab of document.querySelectorAll(".tab")) tab.onclick = () => open(tab.dataset.list);
for (const [id, up] of [["less", false], ["more", true]]) {
	$(id).onclick = () => island.settings.set("interval", stepInterval(island.settings.get("interval"), up));
}

/** The open page: "tools", "settings" or one of the lists. */
let page = null;
/** The open list. */
let list = null;
function open(name) {
	page = name;
	list = name === "tools" || name === "settings" ? null : name;
	if (name === "settings") $("options").replaceChildren();
	options = null;
	render();
	$("rows").scrollTop = $("options").scrollTop = 0;
}

/** What the last press had to say, until the next one. */
let notice = null;
/** What a shortcut did, just now: the island opened the panel to show it. */
const SAID = 8000;
let forget;
function said() {
	const { alert } = shared();
	const left = alert ? alert.at + SAID - Date.now() : 0;
	if (!(left > 0)) return "";
	clearTimeout(forget);
	forget = setTimeout(render, left + 50);
	return alert.text ? `${alert.title}: ${alert.text}` : alert.title;
}
let busy = 0;
async function press(command) {
	busy++;
	render();
	const status = await run(command);
	busy--;
	notice = status?.notice ?? null;
	render();
}

// ── Drawing ────────────────────────────────────────────────────────────────

let pictured;
async function picture(id) {
	if (id === pictured) return;
	pictured = id;
	const url = id ? await readPreview() : "";
	if (id !== pictured) return;
	$("preview").hidden = !url;
	if (url) $("preview").src = url;
}

let thumbs = {};
let thumbsAt = 0;
let filling = false;
const hasThumbs = () => list || shared().status?.screens?.length > 1;
/** Loads the round pictures; the helper makes a few per run. */
async function fillThumbs() {
	if (filling) return;
	filling = true;
	while (hasThumbs()) {
		const { at, missing } = shared().status?.thumbs ?? {};
		if (at && at !== thumbsAt) {
			thumbsAt = at;
			thumbs = await readThumbs();
			render();
		}
		if (!missing || !(await run("thumbs"))) break;
	}
	filling = false;
}

/** A wallpaper's round picture, or its first letter. */
function thumb(item) {
	const el = document.createElement("span");
	el.className = "thumb";
	el.setAttribute("aria-hidden", "true");
	if (thumbs[item.id]) {
		const img = document.createElement("img");
		img.alt = "";
		img.src = thumbs[item.id];
		el.append(img);
	} else {
		el.textContent = [...item.title][0]?.toUpperCase() ?? "";
	}
	return el;
}

/** "1.2 GB", counted like File Explorer does. */
function formatSize(bytes) {
	const units = ["MB", "GB", "TB"];
	let n = bytes / 2 ** 20;
	while (n >= 1000 && units.length > 1) {
		n /= 1024;
		units.shift();
	}
	return `${n.toFixed(n < 10 ? 1 : 0)} ${units[0]}`;
}

/** With several monitors: one wallpaper for all, or a round picture of each. */
function renderScreens(status) {
	const setting = island.settings.get("monitor");
	const each = setting === "each";
	$("screens").hidden = !(status?.screens && status.monitors > 1 && (each || setting === "all"));
	if ($("screens").hidden) return;
	const link = document.createElement("button");
	link.className = "icon";
	icon(link, "each", t(each ? "action.same" : "action.each"));
	link.setAttribute("aria-pressed", String(each));
	link.disabled = busy > 0;
	link.onclick = async () => {
		await island.settings.set("monitor", each ? "all" : "each");
		await press("sync");
	};
	const shown = status.screens.length > 1 ? status.screens : [];
	$("screens").replaceChildren(
		link,
		...shown.map(({ id }, i) => {
			const button = document.createElement("button");
			button.className = "screen";
			button.title = t("action.screen", { number: i + 1 });
			button.setAttribute("aria-label", button.title);
			button.setAttribute("aria-pressed", String(i === status.screen));
			button.disabled = busy > 0;
			button.onclick = () => press(`screen:${i}`);
			const number = document.createElement("b");
			number.textContent = i + 1;
			button.append(thumb({ id, title: "" }), number);
			return button;
		}),
	);
	if (shown.length) void fillThumbs();
}

/** What the open list has to say, next to its tabs. */
function renderSide(status) {
	const pending = status?.pending.at(-1);
	const undo = list === "largest" && pending;
	$("undo-row").hidden = !undo;
	$("undo-row").textContent = t("action.undo");
	renderSteam(status?.steam);
	if (list !== "largest" || !status?.library.size) return;
	const { count, size } = status.library;
	$("steam").hidden = false;
	$("steam").textContent = undo ? t("panel.pending", { title: pending.title }) : t("panel.space", { count, size: formatSize(size) });
	$("steam").title = $("steam").textContent;
}

/** Where the favorites stand with Steam. */
function renderSteam(steam) {
	const shown = list === "favorites" && !!steam?.enabled;
	$("steam").hidden = $("favorites").hidden = !shown;
	if (!shown) return;
	icon($("favorites"), "favorites", t("action.favorites"));
	$("favorites").disabled = busy > 0;
	$("steam").textContent = !steam.open
		? t("panel.steamClosed")
		: steam.error
			? t(`notice.${steam.error}`)
			: steam.reopen
				? t("panel.steamReopen")
				: t(steam.synced && !steam.waiting ? "panel.steamSynced" : "panel.steamWaiting");
	$("steam").title = $("steam").textContent;
}

function render() {
	const { status, error } = shared();
	$("problem").hidden = !error;
	$("player").hidden = !!error || !!page;
	$("tools").hidden = !!error || page !== "tools";
	$("settings").hidden = !!error || page !== "settings";
	$("lists").hidden = !!error || !list;
	if (error) {
		$("problem-title").textContent = t(`helper.${error}`);
		$("problem-text").textContent = t(`helper.${error}Text`);
		$("get").textContent = t("action.getHelper");
		$("again").textContent = t("action.retryHelper");
		return;
	}
	for (const back of document.querySelectorAll(".back")) icon(back, "back", t("action.back"));
	if (list) renderList(status);
	else renderPlayer(status);
	if (page === "settings") renderSettings(status);
}

function renderPlayer(status) {
	const current = status?.current;
	const hold = status && holdOf(status);
	// Something is wrong, rather than the user holding it.
	const broken = hold && hold !== "paused" && hold !== "pinned";
	$("title").textContent = !status
		? t("panel.loading")
		: broken
			? t(`hold.${hold}`)
			: status.external
				? t("panel.external")
				: current?.title || t("panel.none");
	const meta = [];
	if (current?.kind) meta.push(t(`kind.${current.kind}`));
	if (status?.total) meta.push(t("panel.cycle", { played: status.played, total: status.total }));
	if (current?.size) meta.push(formatSize(current.size));
	if (status?.library.remaining) meta.push(t("panel.reading", { count: status.library.remaining }));
	$("meta").textContent = broken ? t(`holdText.${hold}`, { path: status.library.path ?? "" }) : meta.join(" · ");
	$("meta").title = $("meta").textContent;

	const toggle = (name, on, off, pressed, glyph = name) => {
		icon(buttons[name], glyph, t(`action.${pressed ? on : off}`));
		buttons[name].setAttribute("aria-pressed", String(!!pressed));
	};
	icon(buttons.previous, "previous", t("action.previous"));
	icon(buttons.skip, "skip", t("action.skip"));
	icon(buttons.locate, "locate", t("action.locate"));
	icon(buttons.lists, "lists", t("action.lists"));
	icon(buttons.settings, "settings", t("action.settings"));
	icon(buttons.tools, "tools", t("action.tools"));
	icon(buttons.unsubscribe, "unsubscribe", t("action.unsubscribe"));
	toggle("pause", "resume", "pause", status?.paused, status?.paused ? "resume" : "pause");
	toggle("favorite", "unfavorite", "favorite", current?.favorite);
	toggle("pin", "unpin", "pin", status?.pinned);
	toggle("mute", "unmute", "mute", status?.muted);
	toggle("icons", "showIcons", "icons", status?.iconsHidden);
	for (const tile of $("tiles").children) tile.append(tile.title);
	$("tools-title").textContent = t("action.tools");
	icon($("discreet"), status?.discreet ? "eyeOff" : "eye", t(`action.${status?.discreet ? "undiscreet" : "discreet"}`));
	$("discreet").setAttribute("aria-pressed", String(!!status?.discreet));
	$("discreet").disabled = !status || busy > 0;
	renderScreens(status);
	for (const button of Object.values(buttons)) button.disabled = !status || busy > 0;
	buttons.previous.disabled ||= !status?.canGoBack;
	for (const name of ["favorite", "pin", "settings", "locate", "unsubscribe"]) buttons[name].disabled ||= !current;

	icon($("less"), "back", t("action.less"));
	$("less").textContent = "−";
	$("more").title = t("action.more");
	$("more").setAttribute("aria-label", t("action.more"));
	$("every").textContent = t("panel.every", { minutes: island.settings.get("interval") });

	const pending = status?.pending.at(-1);
	const news = !pending && !notice ? said() : "";
	const update = !pending && !news && !!status && older(status.version, HELPER) && (!notice || notice.key === "outdated");
	$("update").hidden = !update;
	$("update").textContent = t("action.update");
	const reopen = !pending && !news && !update && !notice && !!status?.steam?.reopen;
	$("message").hidden = !pending && !notice && !news && !update && !reopen;
	$("message").className = !pending && !update && notice?.error ? "error" : "";
	$("message-text").textContent = pending
		? t("panel.pending", { title: pending.title })
		: news ||
			(update
				? t("panel.update")
				: notice
					? t(`notice.${notice.key}`)
					: reopen
						? t("panel.steamReopen")
						: "");
	$("message-text").title = $("message-text").textContent;
	$("undo").hidden = !pending;
	$("undo").textContent = t("action.undo");
	void picture(current?.id ?? null);
	renderSeek();
	void tick();
}

// ── Moving in a video ──────────────────────────────────────────────────────

/** Where the user is dragging to, or what the helper is preparing. */
let target = null;
function renderSeek() {
	const { status } = shared();
	const video = status?.current?.video;
	$("seek").hidden = !video?.duration;
	if ($("seek").hidden) return;
	const position = target ?? positionOf(video, status.at, Date.now());
	const slider = $("moment");
	slider.max = video.duration;
	slider.value = position;
	slider.disabled = !video.seekable || busy > 0;
	slider.title = t(video.seekable ? "action.seek" : "panel.cantSeek");
	slider.setAttribute("aria-label", slider.title);
	slider.setAttribute("aria-valuetext", formatTime(position));
	slider.style.setProperty("--done", `${(position / video.duration) * 100}%`);
	$("position").textContent = formatTime(position);
	$("duration").textContent = formatTime(video.duration);
}
$("moment").oninput = () => {
	target = Number($("moment").value);
	renderSeek();
};
$("moment").onchange = async () => {
	target = Number($("moment").value);
	// A large video takes a few seconds.
	const slow = setTimeout(() => {
		notice = { key: "preparing" };
		render();
	}, 900);
	await press(`seek:${Math.round(target)}`);
	clearTimeout(slow);
	target = null;
	renderSeek();
};

// ── The wallpaper's settings ───────────────────────────────────────────────

/** The settings on the page: `{ id, rows, values }`. */
let options = null;
let asking = false;
/** Changes for the helper, while it is still busy with the ones before. */
let unsent = {};
let sending = false;

async function send(key, value) {
	options.values[key] = value;
	unsent[key] = value;
	showOptions();
	if (sending) return;
	sending = true;
	while (Object.keys(unsent).length) {
		const values = unsent;
		unsent = {};
		await run("set", values);
	}
	sending = false;
}

function renderSettings(status) {
	const id = status?.current?.id;
	$("settings-title").textContent = status?.current?.title ?? t("panel.none");
	$("restore").textContent = t("action.restore");
	$("restore").hidden = !options?.rows.length;
	// Another wallpaper came up: these aren't its settings.
	if (asking || !id || options?.id === id) return;
	asking = true;
	unsent = {};
	run("settings").then((answer) => {
		asking = false;
		const settings = answer?.settings;
		if (page !== "settings") return;
		if (settings) fillOptions(settings);
		else fillOptions({ id, list: [] }, answer?.notice);
	});
}

function element(tag, className, parent) {
	const el = document.createElement(tag);
	if (className) el.className = className;
	parent?.append(el);
	return el;
}

function range(parent, { min, max, step, label }, value, oninput) {
	const input = element("input", "", parent);
	input.type = "range";
	Object.assign(input, { min, max, step });
	input.setAttribute("aria-label", label);
	const show = (n) => {
		input.value = n;
		input.style.setProperty("--done", `${((n - min) / (max - min)) * 100}%`);
	};
	show(value);
	input.oninput = () => {
		show(input.value);
		oninput(Number(input.value));
	};
	return input;
}

function fillOptions(settings, problem) {
	if (!settings) return;
	const { id, list } = settings;
	options = { id, rows: [], values: Object.fromEntries(list.map((s) => [s.key, s.value])) };
	// Labels come from strangers: always as text.
	options.rows = list.map((setting) => {
		const row = element("div", `option ${setting.type}`);
		const label = element("span", "label", row);
		label.textContent = label.title = setting.label;
		if (setting.type !== "heading") CONTROLS[setting.type](row, setting);
		return { row, when: setting.when };
	});
	$("options").replaceChildren(...options.rows.map((r) => r.row));
	if (!list.length) {
		const empty = element("div", "option heading", $("options"));
		empty.textContent = t(problem ? `notice.${problem.key}` : "panel.noSettings");
	}
	$("restore").hidden = !list.length;
	showOptions();
}

/** Only the settings that do something with the others as they are. */
function showOptions() {
	for (const { row, when } of options.rows) row.hidden = !applies(when, options.values);
}

/** Opens or closes what is below a row; it is made when it is needed. */
function drawer(row, button, fill) {
	button.setAttribute("aria-expanded", "false");
	button.onclick = () => {
		const on = row.classList.toggle("open");
		button.setAttribute("aria-expanded", String(on));
		if (on) fill(element("div", "drawer", row));
		else row.querySelector(".drawer").remove();
	};
}

const CONTROLS = {
	toggle(row, { key, label, value }) {
		const button = element("button", "switch", row);
		button.setAttribute("role", "switch");
		button.setAttribute("aria-label", label);
		button.setAttribute("aria-checked", String(value));
		button.onclick = () => {
			const on = !options.values[key];
			button.setAttribute("aria-checked", String(on));
			void send(key, on);
		};
	},
	slider(row, setting) {
		const output = document.createElement("output");
		output.textContent = formatNumber(setting.value, setting.step);
		range(row, setting, setting.value, (value) => {
			output.textContent = formatNumber(value, setting.step);
			void send(setting.key, value);
		});
		row.append(output);
	},
	choice(row, { key, options: choices }) {
		const button = element("button", "chip", row);
		const show = () => {
			button.textContent = choices.find((c) => c.value === options.values[key])?.label ?? "…";
		};
		drawer(row, button, (box) => {
			for (const choice of choices) {
				const chip = element("button", "chip", box);
				chip.textContent = choice.label;
				chip.setAttribute("aria-pressed", String(choice.value === options.values[key]));
				chip.onclick = () => {
					for (const other of box.children) other.setAttribute("aria-pressed", String(other === chip));
					void send(key, choice.value);
					show();
				};
			}
		});
		show();
	},
	color(row, { key, label, value }) {
		const button = element("button", "swatch", row);
		button.setAttribute("aria-label", label);
		button.style.background = toCss(value);
		drawer(row, button, (box) => {
			const parts = toHsv(options.values[key]);
			for (const [i, name, max] of [[0, "hue", 359], [1, "saturation", 100], [2, "brightness", 100]]) {
				const line = element("label", "", box);
				line.append(t(`color.${name}`));
				range(line, { min: 0, max, step: 1, label: `${label}: ${t(`color.${name}`)}` }, parts[i], (n) => {
					parts[i] = n;
					const color = fromHsv(parts);
					button.style.background = toCss(color);
					void send(key, color);
				});
			}
		});
	},
	text(row, { key, label, value }) {
		const input = element("input", "", row);
		input.type = "text";
		input.maxLength = 500;
		input.value = value;
		input.setAttribute("aria-label", label);
		input.onchange = () => void send(key, input.value);
	},
};

function renderList(status) {
	for (const tab of document.querySelectorAll(".tab")) {
		tab.textContent = t(`panel.${tab.dataset.list}`);
		tab.setAttribute("aria-pressed", String(tab.dataset.list === list));
	}
	renderSide(status);
	void fillThumbs();
	const items = status?.[list] ?? [];
	const scrolled = $("rows").scrollTop;
	$("rows").className = list !== "removed" && items.length ? "two" : "";
	$("rows").replaceChildren(
		...items.map((item) => {
			const row = document.createElement("li");
			row.append(thumb(item));
			// Titles come from strangers: always as text.
			const add = (tag, text, className, onclick, label) => {
				const el = document.createElement(tag);
				el.textContent = text;
				el.className = className;
				if (onclick) el.onclick = onclick;
				if (label) el.title = label;
				el.disabled = busy > 0;
				row.append(el);
			};
			if (list === "favorites") {
				add("button", item.title, "name", () => press(`show:${item.id}`), t("action.show"));
				add("button", "✕", "remove", () => press(`unfavorite:${item.id}`), t("action.unfavorite"));
			} else if (list === "largest") {
				add("button", item.title, "name", () => press(`show:${item.id}`), t("action.show"));
				add("span", formatSize(item.size), "island-dim");
				add("button", "", "remove", () => press(`remove:${item.id}`));
				icon(row.lastChild, "unsubscribe", t("action.remove"));
			} else {
				add("span", item.title, "name");
				add("span", t(`status.${item.status}`), "island-dim");
				if (["failed", "pageOpened", "waiting"].includes(item.status)) {
					add("button", t("action.retry"), "", () => press(`retry:${item.id}`));
				}
				if (item.status !== "pending") add("button", t("action.allow"), "", () => press(`allow:${item.id}`));
			}
			return row;
		}),
	);
	if (!items.length) {
		const empty = document.createElement("li");
		empty.className = "island-dim";
		empty.textContent = t("panel.empty");
		$("rows").append(empty);
	}
	$("rows").scrollTop = scrolled;
}

let committing = false;
async function tick() {
	const { status, memo } = shared();
	if (!status) return;
	if (!page) {
		if (target === null) renderSeek();
		await countDown(status, memo);
	}

	// The island's alarms take 30 s at least: while it's open, the undo time
	// ends when it says it does.
	if (!committing && status.pending.some((p) => p.deadline <= Date.now())) {
		committing = true;
		await press("commit");
		committing = false;
	}
}

async function countDown(status, memo) {
	const hold = holdOf(status);
	const user = hold === "paused" || hold === "pinned";
	const total = island.settings.get("interval") * 60_000;
	const alarm = (await island.alarms.list()).find((a) => a.name === "next");
	const left = alarm ? alarm.due - Date.now() : (memo?.held ?? total / 1000) * 1000;
	$("left").classList.toggle("text", !!hold);
	$("left").textContent = !hold ? formatLeft(left) : user ? t(`hold.${hold}`) : "";
}
setInterval(tick, 1000);

island.state.subscribe(render);
island.settings.subscribe(render);
island.onLocaleChange(render);

render();
void press("sync");
