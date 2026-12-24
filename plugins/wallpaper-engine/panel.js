// Draws the shared status and sends commands. The countdown only ticks while
// this page is open.
import { readPreview, readThumbs, run, shared } from "./helper.js";
import { formatLeft, holdOf, stepInterval } from "./timer.js";

await island.ready;

const HELPER_PAGE = "https://github.com/Wissg/windows-island-wallpaper-engine#install";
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
for (const name of ["previous", "pause", "skip", "favorite", "pin", "mute", "icons", "locate", "lists", "unsubscribe"]) {
	const button = document.createElement("button");
	button.className = name === "unsubscribe" ? "icon danger" : "icon";
	button.onclick = () => (name === "lists" ? open("favorites") : press(name));
	$("buttons").append(button);
	buttons[name] = button;
}
$("undo").onclick = () => press("undo");
$("again").onclick = () => press("sync");
$("get").onclick = () => island.openUrl(HELPER_PAGE);
$("favorites").onclick = () => press("favorites");
$("back").onclick = () => open(null);
for (const tab of document.querySelectorAll(".tab")) tab.onclick = () => open(tab.dataset.list);
for (const [id, up] of [["less", false], ["more", true]]) {
	$(id).onclick = () => island.settings.set("interval", stepInterval(island.settings.get("interval"), up));
}

let list = null;
function open(name) {
	list = name;
	render();
	$("rows").scrollTop = 0;
}

/** What the last press had to say, until the next one. */
let notice = null;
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
/** Loads the lists' pictures; the helper makes a few per run. */
async function fillThumbs() {
	if (filling) return;
	filling = true;
	while (list) {
		const { at, missing } = shared().status?.thumbs ?? {};
		if (at && at !== thumbsAt) {
			thumbsAt = at;
			thumbs = await readThumbs();
			render();
		}
		if (!missing || !(await run("sync"))) break;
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
			: t(steam.synced && !steam.waiting ? "panel.steamSynced" : "panel.steamWaiting");
	$("steam").title = $("steam").textContent;
}

function render() {
	const { status, error } = shared();
	$("problem").hidden = !error;
	$("player").hidden = !!error || !!list;
	$("lists").hidden = !!error || !list;
	if (error) {
		$("problem-title").textContent = t(`helper.${error}`);
		$("problem-text").textContent = t(`helper.${error}Text`);
		$("get").textContent = t("action.getHelper");
		$("again").textContent = t("action.retryHelper");
		return;
	}
	if (list) renderList(status);
	else renderPlayer(status);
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
	icon(buttons.unsubscribe, "unsubscribe", t("action.unsubscribe"));
	toggle("pause", "resume", "pause", status?.paused, status?.paused ? "resume" : "pause");
	toggle("favorite", "unfavorite", "favorite", current?.favorite);
	toggle("pin", "unpin", "pin", status?.pinned);
	toggle("mute", "unmute", "mute", status?.muted);
	toggle("icons", "showIcons", "icons", status?.iconsHidden);
	for (const button of Object.values(buttons)) button.disabled = !status || busy > 0;
	buttons.previous.disabled ||= !status?.canGoBack;
	for (const name of ["favorite", "pin", "locate", "unsubscribe"]) buttons[name].disabled ||= !current;

	icon($("less"), "back", t("action.less"));
	$("less").textContent = "−";
	$("more").title = t("action.more");
	$("more").setAttribute("aria-label", t("action.more"));
	$("every").textContent = t("panel.every", { minutes: island.settings.get("interval") });

	const pending = status?.pending.at(-1);
	$("message").hidden = !pending && !notice;
	$("message").className = !pending && notice?.error ? "error" : "";
	$("message-text").textContent = pending
		? t("panel.pending", { title: pending.title })
		: notice
			? t(`notice.${notice.key}`)
			: "";
	$("undo").hidden = !pending;
	$("undo").textContent = t("action.undo");
	void picture(current?.id ?? null);
	void tick();
}

function renderList(status) {
	icon($("back"), "back", t("action.back"));
	for (const tab of document.querySelectorAll(".tab")) {
		tab.textContent = t(`panel.${tab.dataset.list}`);
		tab.setAttribute("aria-pressed", String(tab.dataset.list === list));
	}
	renderSteam(status?.steam);
	void fillThumbs();
	const items = status?.[list] ?? [];
	const scrolled = $("rows").scrollTop;
	$("rows").className = list === "favorites" && items.length ? "two" : "";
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
			} else {
				add("span", item.title, "name");
				add("span", t(`status.${item.status}`), "island-dim");
				if (item.status === "failed" || item.status === "pageOpened") {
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
	if (!status || list) return;
	const hold = holdOf(status);
	const user = hold === "paused" || hold === "pinned";
	const total = island.settings.get("interval") * 60_000;
	const alarm = (await island.alarms.list()).find((a) => a.name === "next");
	const left = alarm ? alarm.due - Date.now() : (memo?.held ?? total / 1000) * 1000;
	$("left").classList.toggle("text", !!hold);
	$("left").textContent = !hold ? formatLeft(left) : user ? t(`hold.${hold}`) : "";
	$("fill").style.transform = `scaleX(${Math.min(1, Math.max(0, 1 - left / total))})`;

	// The island's alarms take 30 s at least: while it's open, the undo time
	// ends when it says it does.
	if (!committing && status.pending.some((p) => p.deadline <= Date.now())) {
		committing = true;
		await press("commit");
		committing = false;
	}
}
setInterval(tick, 1000);

island.state.subscribe(render);
island.settings.subscribe(render);
island.onLocaleChange(render);

render();
void press("sync");
