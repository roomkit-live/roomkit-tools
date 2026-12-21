//! Typed proposals for a supervised desktop. Decoding never sends input.
//! Hosts decide which tools to offer and authorize each gesture separately.

use roomkit_tools_core::{Definition, ToolError};
use schemars::JsonSchema;
use serde::{Deserialize, de::DeserializeOwned};
use serde_json::{Map, Value, json};
use std::sync::LazyLock;

/// One operation on the main display, in logical points from the top left.
#[derive(Clone, Debug, PartialEq, Eq)]
#[expect(
    missing_docs,
    reason = "Coordinate fields share the display units documented on Gesture"
)]
pub enum Gesture {
    /// Wait for a fresh observation without sending input.
    Observe,
    /// A single primary click.
    Click { x: u32, y: u32 },
    /// Two primary clicks with native double-click semantics.
    DoubleClick { x: u32, y: u32 },
    /// Three primary clicks with native click counts.
    TripleClick { x: u32, y: u32 },
    /// Drag from the observed pointer to another display point.
    Drag {
        x: u32,
        y: u32,
        to_x: u32,
        to_y: u32,
    },
    /// Pixel deltas, positive right and down.
    ScrollPixels { x: u32, y: u32, dx: i32, dy: i32 },
    /// Validated browser request. The host chooses the search endpoint.
    Browser(Navigation),
    /// A secondary click.
    RightClick { x: u32, y: u32 },
    /// Hold the primary button for 650 ms without dragging.
    LongPress { x: u32, y: u32 },
    /// Hover without pressing a button.
    Move { x: u32, y: u32 },
    /// Scroll by signed lines, positive down.
    Scroll { x: u32, y: u32, lines: i32 },
    /// Insert one line of plain text.
    Type { text: String },
    /// Send one key or shortcut.
    Press { key: String },
}

/// Typed browser operations outside the standard gesture catalogue.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Navigation {
    /// Open a web URL without embedded credentials.
    Visit(String),
    /// Escape a query for a host-selected HTTPS service.
    Search {
        /// Trusted base URL without parameters.
        endpoint: &'static str,
        /// Untrusted search terms.
        query: String,
    },
    /// Go back only in a focused browser.
    Back,
}

impl Navigation {
    #[cfg(target_os = "macos")]
    pub(crate) fn input(&self) -> roomkit_tools_computer_use::ForegroundInput<'_> {
        use roomkit_tools_computer_use::ForegroundInput;
        match self {
            Self::Visit(url) => ForegroundInput::OpenUrl(url),
            Self::Search { endpoint, query } => ForegroundInput::WebSearch { endpoint, query },
            Self::Back => ForegroundInput::BrowserBack,
        }
    }

    fn validate(&self) -> Result<(), ToolError> {
        #[cfg(target_os = "macos")]
        return self.input().validate_navigation();
        #[cfg(not(target_os = "macos"))]
        Err(invalid())
    }
}

fn invalid() -> ToolError {
    ToolError::InvalidInput("Invalid desktop gesture".into())
}

impl Gesture {
    /// Pointer destination, if any.
    #[must_use]
    pub fn point(&self) -> Option<(u32, u32)> {
        match *self {
            Self::Click { x, y }
            | Self::DoubleClick { x, y }
            | Self::TripleClick { x, y }
            | Self::Drag { x, y, .. }
            | Self::ScrollPixels { x, y, .. }
            | Self::RightClick { x, y }
            | Self::LongPress { x, y }
            | Self::Move { x, y }
            | Self::Scroll { x, y, .. } => Some((x, y)),
            Self::Observe | Self::Type { .. } | Self::Press { .. } | Self::Browser(_) => None,
        }
    }
    /// A drag requires a second target check before pressing the button.
    #[must_use]
    pub fn drop_point(&self) -> Option<(u32, u32)> {
        match *self {
            Self::Drag { to_x, to_y, .. } => Some((to_x, to_y)),
            _ => None,
        }
    }

    /// Normalize a typed desktop shortcut for review and execution.
    ///
    /// # Errors
    /// Rejects duplicate modifiers and keys unsupported by the driver.
    pub fn shortcut(raw: &str) -> Result<String, ToolError> {
        let (mut modifiers, key) = desktop_shortcut(raw)?;
        modifiers.push(key);
        Ok(modifiers.join("+"))
    }

    /// Check coordinates, text, scroll limits and shortcuts before delivery.
    ///
    /// # Errors
    /// Returns an invalid input error for an unsupported gesture.
    pub fn validate(&self, (width, height): (u32, u32)) -> Result<(), ToolError> {
        match self {
            Self::Type { text }
                if text.trim().is_empty()
                    || text.len() > 1024
                    || text.chars().any(|c| {
                        c.is_control()
                            || matches!(c,'\u{202a}'..='\u{202e}'|'\u{2066}'..='\u{2069}')
                    }) =>
            {
                Err(invalid())
            }
            Self::Scroll { lines, .. } if !(1..=20).contains(&lines.unsigned_abs()) => {
                Err(invalid())
            }
            Self::Browser(request) => request.validate(),
            Self::Drag { x, y, to_x, to_y }
                if (x, y) == (to_x, to_y) || *to_x >= width || *to_y >= height =>
            {
                Err(invalid())
            }
            Self::ScrollPixels { dx, dy, .. }
                if !(1..=10_000).contains(&dx.unsigned_abs().max(dy.unsigned_abs())) =>
            {
                Err(invalid())
            }
            Self::Press { key } => Self::shortcut(key)?
                .eq_ignore_ascii_case(key)
                .then_some(())
                .ok_or_else(invalid),
            _ if self.point().is_some_and(|(x, y)| x >= width || y >= height) => Err(invalid()),
            Self::Observe
            | Self::Click { .. }
            | Self::DoubleClick { .. }
            | Self::TripleClick { .. }
            | Self::Drag { .. }
            | Self::ScrollPixels { .. }
            | Self::RightClick { .. }
            | Self::LongPress { .. }
            | Self::Move { .. }
            | Self::Scroll { .. }
            | Self::Type { .. } => Ok(()),
        }
    }
    /// Whether this operation presses a pointer button.
    #[must_use]
    pub fn uses_button(&self) -> bool {
        matches!(
            self,
            Self::Click { .. }
                | Self::DoubleClick { .. }
                | Self::TripleClick { .. }
                | Self::Drag { .. }
                | Self::RightClick { .. }
                | Self::LongPress { .. }
        )
    }
    /// Stable tool name for an individual gesture.
    #[must_use]
    pub fn kind(&self) -> &'static str {
        match self {
            Self::Click { .. } => "click",
            Self::DoubleClick { .. } => "double_click",
            Self::TripleClick { .. } => "triple_click",
            Self::Drag { .. } => "drag",
            Self::ScrollPixels { .. } => "scroll_pixels",
            Self::Browser(Navigation::Visit(_)) => "visit_url",
            Self::Browser(Navigation::Search { .. }) => "web_search",
            Self::Browser(Navigation::Back) => "history_back",
            Self::RightClick { .. } => "right_click",
            Self::LongPress { .. } => "long_press",
            Self::Move { .. } => "move",
            Self::Scroll { .. } => "scroll",
            Self::Press { .. } => "press",
            Self::Type { .. } => "type",
            Self::Observe => "observe",
        }
    }
}
// Typed integrations can normalize desktop aliases without broadening the
// standard model-facing press tool.
pub(crate) fn desktop_shortcut(raw: &str) -> Result<(Vec<String>, String), ToolError> {
    #[cfg(target_os = "macos")]
    {
        use roomkit_tools_computer_use::ForegroundInput;
        if let Ok(parts) = parse_shortcut(raw) {
            return Ok(parts);
        }
        let (mods, key) = ForegroundInput::parse_shortcut(raw)?;
        // The embedded driver has a narrower key map than Quartz.
        let names = mods.iter().map(String::as_str).collect::<Vec<_>>();
        platform_macos::input::keyboard::layout_key_code(&key, &names).map_err(|_| invalid())?;
        Ok((mods, key))
    }
    #[cfg(not(target_os = "macos"))]
    parse_shortcut(raw)
}

/// Parse a keyboard shortcut into modifiers and one base key.
///
/// # Errors
/// Rejects unknown keys and unsupported or repeated modifiers.
pub fn parse_shortcut(s: &str) -> Result<(Vec<String>, String), ToolError> {
    let lower = s.to_ascii_lowercase();
    let mut parts = lower.split('+');
    let main = parts.next_back().ok_or_else(invalid)?;
    let mut mods = Vec::new();
    for part in parts {
        if !matches!(part, "cmd" | "alt" | "shift") || mods.iter().any(|k| k == part) {
            return Err(invalid());
        }
        mods.push(part.to_owned());
    }
    if matches!(
        main,
        "return"
            | "escape"
            | "tab"
            | "backspace"
            | "space"
            | "left"
            | "right"
            | "up"
            | "down"
            | "["
            | "]"
    ) || matches!(main.as_bytes(), [key] if key.is_ascii_alphanumeric())
    {
        Ok((mods, main.to_owned()))
    } else {
        Err(invalid())
    }
}

/// The model-facing definition and matching strict argument decoder.
pub struct GestureTool {
    definition: Definition,
    decode: Box<dyn Fn(Value) -> Result<Vec<Gesture>, ToolError> + Send + Sync>,
}

impl std::fmt::Debug for GestureTool {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("GestureTool")
            .field("definition", &self.definition)
            .finish_non_exhaustive()
    }
}

impl GestureTool {
    /// The host can clone the input schema to add its own approval fields.
    #[must_use]
    pub fn definition(&self) -> &Definition {
        &self.definition
    }

    /// Parse only this tool's arguments. Validate every resulting gesture
    /// against the observed display before dispatching the first one.
    ///
    /// # Errors
    /// Rejects unexpected fields, invalid argument shapes and sequence lengths.
    pub fn decode(&self, args: Value) -> Result<Vec<Gesture>, ToolError> {
        if !args.is_object() {
            return Err(invalid());
        }
        (self.decode)(args)
    }
}

fn tool<T: DeserializeOwned + JsonSchema + 'static>(
    name: &str,
    description: &str,
    expand: fn(T) -> Result<Vec<Gesture>, ToolError>,
) -> GestureTool {
    let mut definition = Definition::new::<T, ()>(name, description);
    // Strict function-call clients also require explicit empty properties.
    if definition.input_schema.get("properties").is_none() {
        definition.input_schema["properties"] = json!({});
    }
    if definition.input_schema.get("required").is_none() {
        definition.input_schema["required"] = json!([]);
    }
    GestureTool {
        definition,
        decode: Box::new(move |args| expand(serde_json::from_value(args).map_err(|_| invalid())?)),
    }
}

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
#[schemars(inline)]
struct Point {
    x: u32,
    y: u32,
}

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct Sequence {
    // A derived struct also accepts positional arrays in Serde. Require
    // an object at every level of the call, including nested points.
    #[schemars(with = "Vec<Point>", length(min = 2, max = 12))]
    points: Vec<Map<String, Value>>,
}

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct Scroll {
    x: u32,
    y: u32,
    lines: i32,
}

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct Key {
    key: String,
}

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct Text {
    text: String,
}

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct Empty {}

/// Portable host-only catalogue. The driver never receives a raw tool call.
#[must_use]
pub fn catalog() -> &'static [GestureTool] {
    static TOOLS: LazyLock<Vec<GestureTool>> = LazyLock::new(|| {
        vec![
            tool(
                "click_sequence",
                "Two to twelve ordered clicks on one stable visible keypad. Never navigate, approve, or depend on intermediate results.",
                |Sequence { points }| {
                    if !(2..=12).contains(&points.len()) {
                        return Err(invalid());
                    }
                    points
                        .into_iter()
                        .map(|point| {
                            let Point { x, y } = serde_json::from_value(Value::Object(point))
                                .map_err(|_| invalid())?;
                            Ok(Gesture::Click { x, y })
                        })
                        .collect()
                },
            ),
            tool("click", "Left click", |Point { x, y }| {
                Ok(vec![Gesture::Click { x, y }])
            }),
            tool("double_click", "Double click", |Point { x, y }| {
                Ok(vec![Gesture::DoubleClick { x, y }])
            }),
            tool(
                "right_click",
                "Open a context menu, including on a Dock item. Inspect the next image.",
                |Point { x, y }| Ok(vec![Gesture::RightClick { x, y }]),
            ),
            tool(
                "long_press",
                "Hold the primary mouse button at one point for 650 ms, then release. No dragging.",
                |Point { x, y }| Ok(vec![Gesture::LongPress { x, y }]),
            ),
            tool("move", "Hover without clicking", |Point { x, y }| {
                Ok(vec![Gesture::Move { x, y }])
            }),
            tool(
                "scroll",
                "Scroll here by 1 to 20 lines. Positive is down.",
                |Scroll { x, y, lines }| Ok(vec![Gesture::Scroll { x, y, lines }]),
            ),
            tool(
                "press",
                "Keyboard only. One key or shortcut such as cmd+l, cmd+shift+d, return, tab, escape, backspace, space, left, right, up, down",
                |Key { key }| {
                    parse_shortcut(&key)?;
                    Ok(vec![Gesture::Press { key }])
                },
            ),
            tool("type", "Type one line of plain text", |Text { text }| {
                Ok(vec![Gesture::Type { text }])
            }),
            tool("observe", "Observe while content is loading", |Empty {}| {
                Ok(vec![Gesture::Observe])
            }),
        ]
    });
    &TOOLS
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lookup(name: &str) -> &'static GestureTool {
        catalog()
            .iter()
            .find(|tool| tool.definition().name == name)
            .unwrap()
    }

    #[test]
    fn every_tool_has_a_matching_strict_decoder() {
        let point = json!({"x": 4, "y": 6});
        let cases = [
            ("click_sequence", json!({"points":[point,point]})),
            ("click", point.clone()),
            ("double_click", point.clone()),
            ("right_click", point.clone()),
            ("long_press", point.clone()),
            ("move", point),
            ("scroll", json!({"x":4,"y":6,"lines":-1})),
            ("press", json!({"key":"cmd+shift+d"})),
            ("type", json!({"text":"test"})),
            ("observe", json!({})),
        ];
        assert_eq!(catalog().len(), cases.len());
        for (name, mut args) in cases {
            let tool = lookup(name);
            let schema = &tool.definition().input_schema;
            assert_eq!(schema["additionalProperties"], false, "{name}");
            assert!(schema.get("$defs").is_none(), "{schema}");
            for key in args.as_object().unwrap().keys() {
                assert!(schema["properties"].get(key).is_some());
                assert!(schema["required"].as_array().unwrap().contains(&json!(key)));
            }
            let actions = tool.decode(args.clone()).unwrap();
            if name == "click_sequence" {
                assert_eq!(
                    actions,
                    [Gesture::Click { x: 4, y: 6 }, Gesture::Click { x: 4, y: 6 }]
                );
            } else {
                assert_eq!(actions.len(), 1);
                assert_eq!(actions[0].kind(), name);
            }
            for action in actions {
                assert!(action.validate((5, 7)).is_ok());
                if action.point().is_some() {
                    assert!(action.validate((4, 7)).is_err());
                    assert!(action.validate((5, 6)).is_err());
                }
            }
            args["approved"] = json!(true);
            assert!(tool.decode(args).is_err());
            assert!(tool.decode(json!([])).is_err());
        }
    }

    #[test]
    fn sequences_are_bounded_and_never_mix_gestures() {
        let tool = lookup("click_sequence");
        let point = json!({"x": 4, "y": 6});
        for count in [0, 1, 2, 12, 13] {
            let args = json!({"points":vec![point.clone(); count]});
            assert_eq!(tool.decode(args).is_ok(), (2..=12).contains(&count));
        }
        assert!(
            tool.decode(json!({"points":[point,{"x":0,"y":1,"name":"long_press"}]}))
                .is_err()
        );
        assert!(tool.decode(json!({"points":[point, [1,2]]})).is_err());
        let item = &tool.definition().input_schema["properties"]["points"]["items"];
        assert_eq!(item["additionalProperties"], false);
        assert_eq!(item["properties"]["x"]["type"], "integer");
    }

    #[test]
    fn typed_extensions_keep_the_standard_catalogue_closed() {
        assert!(lookup("press").decode(json!({"key":"ctrl+space"})).is_err());
        for gesture in [
            Gesture::TripleClick { x: 1, y: 2 },
            Gesture::Drag {
                x: 1,
                y: 2,
                to_x: 4,
                to_y: 6,
            },
            Gesture::ScrollPixels {
                x: 1,
                y: 2,
                dx: -10000,
                dy: 10,
            },
        ] {
            assert!(
                !catalog()
                    .iter()
                    .any(|t| t.definition().name == gesture.kind())
            );
            assert!(gesture.validate((5, 7)).is_ok());
            assert!(gesture.validate((1, 2)).is_err());
        }
        for invalid in [
            Gesture::Drag {
                x: 1,
                y: 2,
                to_x: 4,
                to_y: 7,
            },
            Gesture::Drag {
                x: 1,
                y: 2,
                to_x: 1,
                to_y: 2,
            },
            Gesture::ScrollPixels {
                x: 1,
                y: 2,
                dx: i32::MIN,
                dy: 1,
            },
            Gesture::ScrollPixels {
                x: 1,
                y: 2,
                dx: 0,
                dy: 0,
            },
        ] {
            assert!(invalid.validate((5, 7)).is_err());
        }
    }

    #[test]
    fn unsupported_input_stops_before_dispatch() {
        for key in ["cmd+cmd+x", "ctrl+space", "cmd+", "a+b", ""] {
            assert!(parse_shortcut(key).is_err());
        }
        for text in [
            " ".into(),
            "a\nb".into(),
            "x\u{202e}".into(),
            "a".repeat(1025),
        ] {
            assert!(Gesture::Type { text }.validate((20, 20)).is_err());
        }
        for lines in [0, i32::MIN, -21, 21] {
            assert!(
                Gesture::Scroll { x: 0, y: 0, lines }
                    .validate((20, 20))
                    .is_err()
            );
        }
    }
}
