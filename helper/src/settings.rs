//! A wallpaper's settings: the ones every wallpaper has and the author's own.
//!
//! What Wallpaper Engine is told through its command line only lasts until the
//! wallpaper is opened again, and its window doesn't show it. So the changes
//! made in the plugin are kept here and sent again each time.

use std::collections::{BTreeMap, HashMap};
use std::path::Path;

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

use crate::library::Kind;

/// Where the changes are kept.
pub const FILE: &str = "properties.json";
const LONGEST_LABEL: usize = 160;
const LONGEST_TEXT: usize = 500;

/// Values by their key.
pub type Values = Map<String, Value>;

/// A change made in the plugin.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Change {
    value: Value,
    /// What Wallpaper Engine had saved then. When that is different now, the
    /// user has changed it there since: that wins.
    #[serde(default)]
    seen: Option<Value>,
}

/// All changes, by wallpaper and key.
#[derive(Serialize, Deserialize, Clone, Debug, Default)]
#[serde(transparent)]
pub struct Changes(HashMap<u64, BTreeMap<String, Change>>);

impl Changes {
    /// The changes of a wallpaper that still count. `saved`: what Wallpaper
    /// Engine has for it.
    pub fn of(&self, id: u64, saved: &Values) -> Values {
        let all = self.0.get(&id).into_iter().flatten();
        all.filter(|(key, change)| saved.get(*key) == change.seen.as_ref())
            .map(|(key, change)| (key.clone(), change.value.clone()))
            .collect()
    }

    /// Takes a new value, or forgets the change when that is how it is without.
    fn set(&mut self, id: u64, setting: &Setting, value: Value, saved: &Values) {
        let changes = self.0.entry(id).or_default();
        let seen = saved.get(&setting.key).cloned();
        if value == *seen.as_ref().unwrap_or(&setting.default) {
            changes.remove(&setting.key);
        } else {
            changes.insert(setting.key.clone(), Change { value, seen });
        }
        if changes.is_empty() {
            self.0.remove(&id);
        }
    }

    /// Changes some values; returns the ones that made sense, to be sent.
    pub fn change(&mut self, id: u64, list: &[Setting], new: &Values, saved: &Values) -> Values {
        let mut sent = Values::new();
        for (key, value) in new {
            let setting = list.iter().find(|s| s.key == *key);
            if let Some((setting, value)) = setting.and_then(|s| Some((s, s.accept(value)?))) {
                self.set(id, setting, value.clone(), saved);
                sent.insert(key.clone(), value);
            }
        }
        sent
    }

    /// Back to how the author made it; returns the values to be sent.
    pub fn restore(&mut self, id: u64, list: &[Setting], saved: &Values) -> Values {
        let changed = list.iter().filter(|s| s.value != s.default);
        let default = |s: &Setting| (s.key.clone(), s.default.clone());
        let new: Values = changed.map(default).collect();
        self.0.remove(&id);
        self.change(id, list, &new, saved)
    }
}

#[derive(Serialize, Clone, Debug, PartialEq)]
pub struct Choice {
    pub value: Value,
    pub label: String,
}

#[derive(Serialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Control {
    Color,
    Toggle,
    Slider,
    Choice,
    Text,
    /// Only words: a title or a remark between the others.
    Heading,
}

#[derive(Serialize, Clone, Debug)]
pub struct Setting {
    pub key: String,
    /// From the author: always shown as text.
    pub label: String,
    #[serde(rename = "type")]
    pub control: Control,
    pub value: Value,
    pub default: Value,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub min: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub max: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub step: Option<f64>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub options: Vec<Choice>,
    /// When it applies, like `clock.value == true`. The panel works it out.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub when: String,
}

impl Setting {
    fn new(key: &str, label: String, control: Control, default: Value) -> Self {
        Self {
            key: key.into(),
            label,
            control,
            value: default.clone(),
            default,
            min: None,
            max: None,
            step: None,
            options: vec![],
            when: String::new(),
        }
    }

    /// The value as this setting takes it, if it can.
    fn accept(&self, value: &Value) -> Option<Value> {
        match self.control {
            Control::Heading => None,
            Control::Toggle => value.is_boolean().then(|| value.clone()),
            Control::Choice => {
                let known = self.options.iter().any(|o| o.value == *value);
                known.then(|| value.clone())
            }
            Control::Slider => Some(number(value.as_f64()?.clamp(self.min?, self.max?))),
            Control::Color => {
                let parts = value.as_str()?.split_whitespace().map(str::parse::<f64>);
                let parts: Vec<f64> = parts.collect::<Result<_, _>>().ok()?;
                let ok = parts.len() == 3 && parts.iter().all(|n| (0.0..=1.0).contains(n));
                ok.then(|| value.clone())
            }
            Control::Text => {
                let text: String = value.as_str()?.chars().take(LONGEST_TEXT).collect();
                Some(text.into())
            }
        }
    }
}

/// `3`, not `3.0`: that is how Wallpaper Engine saves them.
fn number(n: f64) -> Value {
    if n.fract() == 0.0 && n.abs() < 1e15 {
        json!(n as i64)
    } else {
        json!((n * 1e6).round() / 1e6)
    }
}

/// Wallpaper Engine's own words, in the user's language.
#[derive(Default)]
pub struct Words(HashMap<String, String>);

impl Words {
    /// `language`: how Wallpaper Engine names it (`fr-fr`), or Steam (`french`).
    pub fn load(engine: &Path, language: &str) -> Self {
        let read = |name: &str| {
            let path = engine.join(format!(r"locale\ui_{name}.json"));
            let text = std::fs::read_to_string(path).ok()?;
            serde_json::from_str(text.trim_start_matches('\u{feff}')).ok()
        };
        let known = LANGUAGES.iter().find(|(steam, _)| *steam == language);
        let name = known.map_or(language, |(_, name)| name);
        let plain = |c: char| c.is_ascii_alphanumeric() || c == '-';
        let mine = Some(name).filter(|n| !n.is_empty() && n.chars().all(plain));
        let words = mine.and_then(read).or_else(|| read("en-us"));
        Self(words.unwrap_or_default())
    }

    /// What an author's text says, without its HTML. It can also be the name of
    /// one of Wallpaper Engine's words.
    fn read(&self, text: &str) -> String {
        plain_text(self.0.get(text).map_or(text, String::as_str))
    }
}

/// Steam's names of languages, and Wallpaper Engine's.
const LANGUAGES: [(&str, &str); 30] = [
    ("arabic", "ar-sa"),
    ("brazilian", "pt-br"),
    ("bulgarian", "bg-bg"),
    ("czech", "cs-cz"),
    ("danish", "da-dk"),
    ("dutch", "nl-nl"),
    ("english", "en-us"),
    ("finnish", "fi-fi"),
    ("french", "fr-fr"),
    ("german", "de-de"),
    ("greek", "el-gr"),
    ("hungarian", "hu-hu"),
    ("indonesian", "id-id"),
    ("italian", "it-it"),
    ("japanese", "ja-jp"),
    ("koreana", "ko-kr"),
    ("latam", "es-419"),
    ("malay", "ms-my"),
    ("norwegian", "nb-no"),
    ("polish", "pl-pl"),
    ("portuguese", "pt-pt"),
    ("romanian", "ro-ro"),
    ("russian", "ru-ru"),
    ("schinese", "zh-chs"),
    ("spanish", "es-es"),
    ("swedish", "sv-se"),
    ("tchinese", "zh-cht"),
    ("thai", "th-th"),
    ("turkish", "tr-tr"),
    ("ukrainian", "uk-ua"),
];

/// `<b>Clock</b> &amp; date` → `Clock & date`
fn plain_text(html: &str) -> String {
    let (mut out, mut rest) = (String::new(), html);
    while let Some(start) = rest.find('<') {
        out.push_str(&rest[..start]);
        let tag = rest[start + 1..].starts_with(|c: char| c.is_ascii_alphabetic() || c == '/');
        match rest[start..].find('>').filter(|_| tag) {
            Some(end) => {
                out.push(' ');
                rest = &rest[start + end + 1..];
            }
            // Just a sign: `a < b`.
            None => {
                out.push('<');
                rest = &rest[start + 1..];
            }
        }
    }
    out.push_str(rest);
    for (code, sign) in [
        ("&nbsp;", " "),
        ("&lt;", "<"),
        ("&gt;", ">"),
        ("&quot;", "\""),
        ("&#39;", "'"),
        ("&amp;", "&"),
    ] {
        out = out.replace(code, sign);
    }
    let words = out.split_whitespace().collect::<Vec<_>>().join(" ");
    match words.char_indices().nth(LONGEST_LABEL) {
        Some((end, _)) => format!("{}…", &words[..end]),
        None => words,
    }
}

/// The image filters that come with Wallpaper Engine, in its order.
const FILTERS: [&str; 25] = [
    "k23_b",
    "lutx32_adventure",
    "lutx32_coloration",
    "simple_film",
    "lutx32_bluenavy",
    "80s_post-apocalyptic_action",
    "desert_4",
    "desperado",
    "lutx32_dusk",
    "lutx32_honeyb",
    "lutx32_sandyskyd",
    "lutx32_slate",
    "lutx32_westernf",
    "setting_sun",
    "tower",
    "lutx32_amber",
    "aliens_2",
    "lutx32_daisy",
    "lutx32_emeraldd",
    "lutx32_ferne",
    "lutx32_backsea",
    "lutx32_beach",
    "lutx32_studio",
    "sharp_wasteland",
    "gamebob_2",
];

/// The settings that every wallpaper of this kind has.
fn general(kind: Kind, words: &Words) -> Vec<Setting> {
    let word = |name: &str| words.read(&format!("ui_browse_properties_{name}"));
    let toggle = |key, name, on: bool| Setting::new(key, word(name), Control::Toggle, on.into());
    let slider = |key, name, (min, default, max): (i32, i32, i32), when: &str| Setting {
        min: Some(min.into()),
        max: Some(max.into()),
        step: Some(1.0),
        when: when.into(),
        ..Setting::new(key, word(name), Control::Slider, default.into())
    };
    let choice = |key, name, options: Vec<Choice>| {
        let first = options[0].value.clone();
        Setting {
            options,
            ..Setting::new(key, word(name), Control::Choice, first)
        }
    };
    let half = (0, 50, 100);
    // Videos ignore the ones that are only for scenes.
    let scene = kind == Kind::Scene;

    let mut out = vec![
        slider("volume", "volume", half, ""),
        slider("rate", "playback_rate", (10, 100, 200), ""),
    ];
    if scene {
        out.push(toggle("cameraparallax", "mouse_parallax", true));
    }
    let ways = ["cover", "fill", "stretch", "center", "free"];
    let ways = ways.iter().enumerate().map(|(i, way)| Choice {
        value: i.into(),
        label: word(&format!("alignment_{way}")),
    });
    out.push(choice("alignment", "alignment", ways.collect()));
    for (key, name, range, when) in [
        (
            "alignmentposition",
            "alignment_position",
            half,
            "alignment.value < 2",
        ),
        (
            "alignmentx",
            "alignment_horizontal",
            half,
            "alignment.value > 2",
        ),
        (
            "alignmenty",
            "alignment_vertical",
            half,
            "alignment.value > 2",
        ),
        (
            "alignmentz",
            "alignment_zoom",
            (1, 100, 200),
            "alignment.value == 4",
        ),
    ] {
        out.push(slider(key, name, range, when));
    }
    if scene {
        let flip = "alignment_flip_horizontally";
        out.push(toggle("alignmentfliph", flip, false));
        let none = Choice {
            value: "".into(),
            label: word("image_filter_none"),
        };
        let filters = FILTERS.iter().map(|name| Choice {
            value: (*name).into(),
            label: words.read(&format!("ui_browse_lut_filter_{name}")),
        });
        let filters = std::iter::once(none).chain(filters).collect();
        out.push(choice("wcc_v", "image_filter", filters));
        out.push(Setting {
            label: words.read("ui_editor_properties_strength"),
            ..slider("wcc_amt", "", (0, 100, 100), "wcc_v.value")
        });
    }
    out.push(toggle("wec_e", "show_color_options", false));
    for (key, name) in [
        ("wec_brs", "brightness"),
        ("wec_con", "contrast"),
        ("wec_sa", "saturation"),
        ("wec_hue", "hue_shift"),
    ] {
        out.push(slider(key, name, half, "wec_e.value"));
    }
    out
}

/// One of the author's settings; `None` for those that need a file.
fn own(key: &str, raw: &Value, words: &Words) -> Option<Setting> {
    let text = |name: &str| raw[name].as_str().unwrap_or_default();
    let control = match text("type") {
        "color" => Control::Color,
        "bool" => Control::Toggle,
        "slider" => Control::Slider,
        "combo" => Control::Choice,
        "textinput" => Control::Text,
        "text" | "group" | "" => Control::Heading,
        _ => return None,
    };
    let label = words.read(text("text"));
    if control == Control::Heading && label.is_empty() {
        return None;
    }
    let label = if label.is_empty() { key.into() } else { label };
    let value = &raw["value"];
    let mut out = Setting::new(key, label, control, Value::Null);
    out.when = text("condition").into();
    out.default = match control {
        Control::Slider => {
            let (min, max) = (raw["min"].as_f64()?, raw["max"].as_f64()?);
            if min >= max {
                return None;
            }
            let whole = raw["fraction"] != true;
            let usual = if whole { 1.0 } else { (max - min) / 100.0 };
            let step = raw["step"].as_f64().filter(|s| *s > 0.0);
            (out.min, out.max) = (Some(min), Some(max));
            out.step = Some(step.unwrap_or(usual));
            number(value.as_f64().unwrap_or(min))
        }
        Control::Choice => {
            let options = raw["options"].as_array()?.iter().map(|o| Choice {
                value: o["value"].clone(),
                label: words.read(o["label"].as_str().unwrap_or_default()),
            });
            out.options = options.collect();
            let first = out.options.first()?.value.clone();
            if value.is_null() {
                first
            } else {
                value.clone()
            }
        }
        Control::Toggle => (*value == true).into(),
        Control::Text => value.as_str().unwrap_or_default().into(),
        Control::Color => value.as_str().unwrap_or("1 1 1").into(),
        Control::Heading => Value::Null,
    };
    out.value = out.default.clone();
    Some(out)
}

/// The settings of a wallpaper, with their default values, in the order that
/// Wallpaper Engine shows them. `project`: its `project.json`.
pub fn list(project: &Value, kind: Kind, words: &Words) -> Vec<Setting> {
    let properties = project["general"]["properties"].as_object();
    let read = |(key, raw): (&String, &Value)| {
        let order = raw["order"].as_f64().unwrap_or(0.0);
        Some((order, own(key, raw, words)?))
    };
    let mut own: Vec<_> = properties.into_iter().flatten().filter_map(read).collect();
    own.sort_by(|a, b| a.0.total_cmp(&b.0));
    let mut own: Vec<Setting> = own.into_iter().map(|(_, s)| s).collect();
    let color = own.iter().position(|s| s.key == "schemecolor");
    let mut out: Vec<Setting> = color.map(|i| own.remove(i)).into_iter().collect();
    // Applications have none of these.
    if kind != Kind::Application {
        out.extend(general(kind, words));
    }
    out.extend(own);
    out
}

/// Puts the values that count now into the list.
pub fn fill(list: &mut [Setting], saved: &Values, changes: &Values) {
    for setting in list {
        let value = changes.get(&setting.key).or(saved.get(&setting.key));
        if let Some(value) = value.and_then(|v| setting.accept(v)) {
            setting.value = value;
        }
    }
}

/// The JSON for Wallpaper Engine's command line: plain ASCII, and nothing in it
/// that could end it early.
pub fn to_argument(values: &Values) -> String {
    let mut out = String::new();
    for c in Value::Object(values.clone()).to_string().chars() {
        if c.is_ascii() && c != '~' {
            out.push(c);
        } else {
            for unit in c.encode_utf16(&mut [0; 2]) {
                out.push_str(&format!("\\u{unit:04x}"));
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn values(json: Value) -> Values {
        json.as_object().unwrap().clone()
    }

    fn sample() -> Vec<Setting> {
        let project = json!({ "general": { "properties": {
            "clock": { "order": 102, "type": "bool", "text": "<b>Show the time</b><br>", "value": true },
            "size": { "order": 103, "type": "slider", "text": "Size", "min": 0, "max": 2,
                      "fraction": true, "step": 0.1, "value": 1.0, "condition": "clock.value == true" },
            "title": { "order": 101, "type": "group", "text": "Clock &amp; date" },
            "blank": { "order": 100, "text": "<hr>" },
            "outfit": { "order": 104, "type": "combo", "text": "Outfit", "value": "1",
                        "options": [{ "label": "A", "value": "0" }, { "label": "B", "value": "1" }] },
            "image": { "order": 105, "type": "scenetexture", "text": "Image" },
            "schemecolor": { "order": 0, "type": "color", "text": "ui_browse_properties_scheme_color", "value": "0 0 0" },
        }}});
        let words = [("ui_browse_properties_scheme_color", "Couleur")];
        let words = words.map(|(k, v)| (k.into(), v.into()));
        list(&project, Kind::Scene, &Words(words.into()))
    }

    #[test]
    fn lists_what_can_be_changed_in_order_and_as_plain_text() {
        let list = sample();
        assert_eq!((&*list[0].key, &*list[0].label), ("schemecolor", "Couleur"));
        let own = &list[list.len() - 4..];
        let shown: Vec<_> = own.iter().map(|s| (&*s.label, s.control)).collect();
        assert_eq!(
            shown,
            [
                ("Clock & date", Control::Heading),
                ("Show the time", Control::Toggle),
                ("Size", Control::Slider),
                ("Outfit", Control::Choice),
            ]
        );
        assert_eq!(own[2].when, "clock.value == true");
        let video = super::list(&json!({}), Kind::Video, &Words::default());
        assert!(video.iter().any(|s| s.key == "alignment"));
        assert!(!video.iter().any(|s| s.key == "wcc_v"), "it ignores them");
        assert_eq!(plain_text("a < b <i>c</i>"), "a < b c");
    }

    #[test]
    fn keeps_changes_until_wallpaper_engine_has_newer_ones() {
        let (list, mut changes) = (sample(), Changes::default());
        let saved = values(json!({ "outfit": "0" }));
        let new = values(json!({
            "clock": false, "size": 9, "outfit": "1", "rate": "fast", "unknown": 1,
        }));
        let sent = changes.change(5, &list, &new, &saved);
        let expected = values(json!({ "clock": false, "size": 2, "outfit": "1" }));
        assert_eq!(sent, expected, "clamped, and only what it knows");
        assert_eq!(changes.of(5, &saved), expected);
        assert!(changes.of(6, &saved).is_empty());

        // Kept in a file in between.
        let text = serde_json::to_string(&changes).unwrap();
        let mut changes: Changes = serde_json::from_str(&text).unwrap();
        let later = values(json!({ "outfit": "0", "clock": true }));
        let left = values(json!({ "size": 2, "outfit": "1" }));
        assert_eq!(changes.of(5, &later), left, "changed over there since");

        changes.change(5, &list, &values(json!({ "outfit": "0" })), &saved);
        assert_eq!(changes.of(5, &saved).len(), 2, "like without a change");
    }

    #[test]
    fn restores_what_the_author_chose() {
        let (mut list, mut changes) = (sample(), Changes::default());
        let saved = values(json!({ "outfit": "0" }));
        changes.change(5, &list, &values(json!({ "size": 0.5 })), &saved);
        fill(&mut list, &saved, &changes.of(5, &saved));
        let sent = changes.restore(5, &list, &saved);
        assert_eq!(sent, values(json!({ "size": 1, "outfit": "1" })));
        assert_eq!(changes.of(5, &saved), values(json!({ "outfit": "1" })));
    }

    #[test]
    fn nothing_a_user_types_can_end_the_command() {
        let typed = "é)~END \"x\" 😀";
        let text = to_argument(&values(json!({ "t": typed })));
        assert!(text.is_ascii() && !text.contains('~'), "{text}");
        let back: Value = serde_json::from_str(&text).unwrap();
        assert_eq!(back["t"], typed);
    }
}
