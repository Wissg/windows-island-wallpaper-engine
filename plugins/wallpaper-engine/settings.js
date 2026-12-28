// What the page with a wallpaper's settings has to work out.

const TOKEN = /\s*(\|\||&&|[=!]==?|[<>]=?|[!()]|"[^"]*"|'[^']*'|-?\d+(?:\.\d+)?|[^\s|&=!<>()"']+)/y;

const COMPARE = {
	// Loosely: "1" and 1 are the same choice.
	"==": (a, b) => a == b,
	"===": (a, b) => a === b,
	"!=": (a, b) => a != b,
	"!==": (a, b) => a !== b,
	"<": (a, b) => a < b,
	"<=": (a, b) => a <= b,
	">": (a, b) => a > b,
	">=": (a, b) => a >= b,
};

/**
 * Whether a setting applies: authors write conditions like
 * `clock.value == true && (size.value > 1 || !date.value)`. They are strangers,
 * so nothing here is run as code. One that makes no sense always applies.
 */
export function applies(condition, values) {
	const text = (condition ?? "").trim();
	const tokens = [];
	for (let end = 0; end < text.length; end = TOKEN.lastIndex) {
		TOKEN.lastIndex = end;
		const found = TOKEN.exec(text);
		if (!found) return true;
		tokens.push(found[1]);
	}
	if (!tokens.length) return true;

	let at = 0;
	const any = () => {
		let left = all();
		while (tokens[at] === "||") {
			at++;
			const right = all();
			left = left || right;
		}
		return left;
	};
	const all = () => {
		let left = comparison();
		while (tokens[at] === "&&") {
			at++;
			const right = comparison();
			left = left && right;
		}
		return left;
	};
	const comparison = () => {
		const left = single();
		if (!Object.hasOwn(COMPARE, tokens[at] ?? "")) return left;
		const compare = COMPARE[tokens[at++]];
		return compare(left, single());
	};
	const single = () => {
		const token = tokens[at++];
		if (token === "!") return !single();
		if (token === "(") {
			const inner = any();
			if (tokens[at++] !== ")") throw new Error("no )");
			return inner;
		}
		if (token === undefined || /^[|&=<>)]/.test(token)) throw new Error("no value");
		if (/^["']/.test(token)) return token.slice(1, -1);
		if (/^-?\d/.test(token)) return Number(token);
		if (token === "true" || token === "false") return token === "true";
		const key = token.replace(/\.value$/, "");
		return Object.hasOwn(values, key) ? values[key] : undefined;
	};
	try {
		const result = any();
		return at === tokens.length ? !!result : true;
	} catch {
		return true;
	}
}

/** Wallpaper Engine's "r g b" (0 to 1) as [hue 0–359, saturation 0–100, brightness 0–100]. */
export function toHsv(color) {
	const [r, g, b] = color.split(/\s+/).map(Number);
	const max = Math.max(r, g, b);
	const range = max - Math.min(r, g, b);
	let hue = 0;
	if (range) hue = max === r ? ((g - b) / range + 6) % 6 : max === g ? (b - r) / range + 2 : (r - g) / range + 4;
	return [Math.round(hue * 60) % 360, Math.round(max && (range / max) * 100), Math.round(max * 100)];
}

export function fromHsv([hue, saturation, brightness]) {
	const part = (n) => {
		const k = (n + hue / 60) % 6;
		const value = (brightness / 100) * (1 - (saturation / 100) * Math.max(0, Math.min(k, 4 - k, 1)));
		return Number(value.toFixed(5));
	};
	return [part(5), part(3), part(1)].join(" ");
}

/** For CSS. */
export const toCss = (color) => `rgb(${color.split(/\s+/).map((n) => Math.round(n * 255)).join(" ")})`;

/** "0.5", "12": as many decimals as the slider's steps have. */
export function formatNumber(value, step = 1) {
	const decimals = Math.min(3, (String(step).split(".")[1] ?? "").length);
	return Number(value).toFixed(decimals);
}

/** Where a video is now, going by when the helper last knew. */
export function positionOf(video, at, now) {
	if (!video?.duration) return 0;
	return (video.position + (Math.max(0, now - at) * video.rate) / 100) % video.duration;
}
