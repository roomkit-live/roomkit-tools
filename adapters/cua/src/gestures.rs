//! Typed proposals for a supervised desktop. Decoding never sends input.
//! Hosts decide which tools to offer and authorize each gesture separately.

use roomkit_tools_core::{Definition, ToolError};
use schemars::JsonSchema;
use serde::{Deserialize, de::DeserializeOwned};
use serde_json::{Map, Value, json};
use std::sync::LazyLock;

const MAX_SCROLL_LINES: i32 = 20;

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
    /// A secondary click.
    RightClick { x: u32, y: u32 },
    /// Hold the primary button for 650 ms without dragging.
    LongPress { x: u32, y: u32 },
    /// Hold the primary button along one stroke, from its first point to its
    /// last. The line is straight between two points, or a smooth curve through
    /// them all. One point makes a dot.
    Draw {
        points: Vec<(u32, u32)>,
        curved: bool,
    },
    /// Hover without pressing a button.
    Move { x: u32, y: u32 },
    /// Scroll by signed lines, positive down.
    Scroll { x: u32, y: u32, lines: i32 },
    /// Insert one line of plain text.
    Type { text: String },
    /// Send one key or shortcut.
    Press { key: String },
    /// Fill in a secret, named by its reference. The host reads the value and
    /// delivers it itself: no backend accepts this gesture.
    Fill { secret: String },
}

const FILL: &str = "fill_secret";
/// The most strokes of one drawing, and the most points of one stroke.
const STROKES: usize = 24;
const POINTS: usize = 64;

fn invalid() -> ToolError {
    ToolError::InvalidInput("Invalid desktop gesture".into())
}

impl Gesture {
    /// Pointer destination, if any. A stroke starts there.
    #[must_use]
    pub fn point(&self) -> Option<(u32, u32)> {
        match *self {
            Self::Click { x, y }
            | Self::DoubleClick { x, y }
            | Self::RightClick { x, y }
            | Self::LongPress { x, y }
            | Self::Move { x, y }
            | Self::Scroll { x, y, .. } => Some((x, y)),
            Self::Draw { ref points, .. } => points.first().copied(),
            Self::Observe | Self::Type { .. } | Self::Press { .. } | Self::Fill { .. } => None,
        }
    }
    /// Check coordinates, text, scroll limits and shortcuts before delivery.
    ///
    /// # Errors
    /// Returns an invalid input error for an unsupported gesture.
    pub fn validate(&self, (width, height): (u32, u32)) -> Result<(), ToolError> {
        match self {
            Self::Type { text } | Self::Fill { secret: text }
                if text.trim().is_empty()
                    || text.len() > 1024
                    || text.chars().any(|c| {
                        c.is_control()
                            || matches!(c,'\u{202a}'..='\u{202e}'|'\u{2066}'..='\u{2069}')
                    }) =>
            {
                Err(invalid())
            }
            Self::Scroll { lines, .. }
                if *lines == 0 || !(-MAX_SCROLL_LINES..=MAX_SCROLL_LINES).contains(lines) =>
            {
                Err(invalid())
            }
            Self::Press { key } => parse_shortcut(key).map(|_| ()),
            Self::Draw { points, .. }
                if !(1..=POINTS).contains(&points.len())
                    || points.iter().any(|&(x, y)| x >= width || y >= height) =>
            {
                Err(invalid())
            }
            _ if self.point().is_some_and(|(x, y)| x >= width || y >= height) => Err(invalid()),
            Self::Observe
            | Self::Click { .. }
            | Self::DoubleClick { .. }
            | Self::RightClick { .. }
            | Self::LongPress { .. }
            | Self::Draw { .. }
            | Self::Move { .. }
            | Self::Scroll { .. }
            | Self::Type { .. }
            | Self::Fill { .. } => Ok(()),
        }
    }
    /// Whether this operation presses a pointer button.
    #[must_use]
    pub fn uses_button(&self) -> bool {
        matches!(
            self,
            Self::Click { .. }
                | Self::DoubleClick { .. }
                | Self::RightClick { .. }
                | Self::LongPress { .. }
                | Self::Draw { .. }
        )
    }
    /// Stable tool name for an individual gesture.
    #[must_use]
    pub fn kind(&self) -> &'static str {
        match self {
            Self::Click { .. } => "click",
            Self::DoubleClick { .. } => "double_click",
            Self::RightClick { .. } => "right_click",
            Self::LongPress { .. } => "long_press",
            Self::Draw { .. } => "draw",
            Self::Move { .. } => "move",
            Self::Scroll { .. } => "scroll",
            Self::Press { .. } => "press",
            Self::Type { .. } => "type",
            Self::Fill { .. } => FILL,
            Self::Observe => "observe",
        }
    }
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
struct Drawing {
    // The schema leaves the limits to the description and to the decoder.
    // Providers that compile a schema can refuse long lists in one another.
    #[schemars(with = "Vec<Stroke>")]
    strokes: Vec<Map<String, Value>>,
}

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
#[schemars(inline)]
struct Stroke {
    // One text for the whole line. A figure can have a hundred points, and an
    // object for each would take the model many more tokens.
    #[schemars(description = "Pairs x,y separated by spaces, such as 200,300 200,520 480,520.")]
    points: String,
    #[schemars(
        description = "True for a smooth curve through the points, such as a circle that ends on its first point. False for straight lines between them."
    )]
    curved: bool,
}

// The points of a stroke, written as in the `points` of an SVG polyline: whole
// numbers between spaces or commas, two for each point.
fn line(points: &str) -> Result<Vec<(u32, u32)>, ToolError> {
    let numbers: Vec<u32> = points
        .split(|c: char| c == ',' || c.is_ascii_whitespace())
        .filter(|number| !number.is_empty())
        .map(|number| number.parse().map_err(|_| invalid()))
        .collect::<Result<_, _>>()?;
    let (points, rest) = numbers.as_chunks();
    if !rest.is_empty() || !(1..=POINTS).contains(&points.len()) {
        return Err(invalid());
    }
    Ok(points.iter().map(|&[x, y]| (x, y)).collect())
}

// The coordinates of an ordered list of points, never as positional arrays.
fn places(points: Vec<Map<String, Value>>) -> Result<Vec<(u32, u32)>, ToolError> {
    points
        .into_iter()
        .map(|point| {
            let Point { x, y } =
                serde_json::from_value(Value::Object(point)).map_err(|_| invalid())?;
            Ok((x, y))
        })
        .collect()
}

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct Scroll {
    x: u32,
    y: u32,
    #[schemars(schema_with = "scroll_lines_schema")]
    lines: i32,
}

// Zero is not a scroll. Express both directions in the tool contract as
// well as checking them at the input boundary for unconstrained clients.
fn scroll_lines_schema(_: &mut schemars::SchemaGenerator) -> schemars::Schema {
    schemars::json_schema!({
        "anyOf": [
            { "type": "integer", "minimum": -MAX_SCROLL_LINES, "maximum": -1 },
            { "type": "integer", "minimum": 1, "maximum": MAX_SCROLL_LINES }
        ]
    })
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
struct Secret {
    secret: String,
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
                    let clicks = places(points)?.into_iter();
                    Ok(clicks.map(|(x, y)| Gesture::Click { x, y }).collect())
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
            tool(
                "draw",
                "Draw freehand on a canvas: 1 to 24 strokes of 1 to 64 points, in order. Each stroke holds the primary mouse button from its first point to its last, then releases it. One point makes a dot. A pen or a brush must be active: any other tool would select or move what is under the stroke.",
                |Drawing { strokes }| {
                    if !(1..=STROKES).contains(&strokes.len()) {
                        return Err(invalid());
                    }
                    strokes
                        .into_iter()
                        .map(|stroke| {
                            let Stroke { points, curved } =
                                serde_json::from_value(Value::Object(stroke))
                                    .map_err(|_| invalid())?;
                            let points = line(&points)?;
                            Ok(Gesture::Draw { points, curved })
                        })
                        .collect()
                },
            ),
            tool("move", "Hover without clicking", |Point { x, y }| {
                Ok(vec![Gesture::Move { x, y }])
            }),
            tool(
                "scroll",
                "Scroll over the visible content at (x, y). Use 1 to 20 lines down or -1 to -20 up. For longer distances, inspect the next image before continuing.",
                |Scroll { x, y, lines }| Ok(vec![Gesture::Scroll { x, y, lines }]),
            ),
            tool(
                "press",
                "Keyboard only. One key or shortcut such as cmd+l, cmd+shift+d, return, tab, escape, backspace, space, left, right, up, down",
                |Key { key }| Ok(vec![Gesture::Press { key }]),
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

/// The tool that names a secret to fill in, for these references only. It is
/// not in [`catalog`]: offer it when the person has set up a secret, and ask them
/// before each use. The value never goes through a tool call.
#[must_use]
pub fn fill_secret(references: Vec<String>) -> GestureTool {
    let mut tool = tool(
        FILL,
        "Fill in a password or another secret that the person saved, by its reference. You never see the value. Click its field first: the keyboard must be in a field that hides what is typed.",
        |Secret { secret }| Ok(vec![Gesture::Fill { secret }]),
    );
    tool.definition.input_schema["properties"]["secret"]["enum"] = json!(references);
    let decode = tool.decode;
    tool.decode = Box::new(move |args| {
        if references.iter().any(|known| args["secret"] == **known) {
            decode(args)
        } else {
            Err(invalid())
        }
    });
    tool
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_known_reference_can_be_filled_in() {
        let known = "secret://portal/password".to_owned();
        let tool = fill_secret(vec![known.clone()]);
        assert_eq!(tool.definition().name, "fill_secret");
        let schema = &tool.definition().input_schema;
        assert_eq!(schema["properties"]["secret"]["enum"], json!([known]));
        assert_eq!(schema["required"], json!(["secret"]));
        assert_eq!(schema["additionalProperties"], false);
        let gestures = tool.decode(json!({ "secret": known })).unwrap();
        assert_eq!(
            gestures,
            [Gesture::Fill {
                secret: known.clone()
            }]
        );
        assert!(gestures[0].validate((1, 1)).is_ok());
        assert_eq!(gestures[0].kind(), "fill_secret");
        assert_eq!(gestures[0].point(), None);
        for wrong in [
            json!({"secret": "secret://portal/pin"}),
            json!({"secret": [known]}),
            json!({"secret": known, "text": "x"}),
            json!({}),
            json!([known]),
        ] {
            assert!(tool.decode(wrong).is_err());
        }
        assert!(catalog().iter().all(|tool| tool.definition().name != FILL));
    }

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
            (
                "draw",
                json!({"strokes":[{"points":"0,1 4,6","curved":true}]}),
            ),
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
                // The last point of a stroke counts as much as its first one.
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
    fn scroll_schema_and_validation_agree_in_both_directions() {
        let tool = lookup("scroll");
        let ranges = tool.definition().input_schema["properties"]["lines"]["anyOf"]
            .as_array()
            .unwrap();
        for lines in [i32::MIN, -21, -20, -1, 0, 1, 20, 21, i32::MAX] {
            let allowed = matches!(lines, -20..=-1 | 1..=20);
            let in_schema = ranges.iter().any(|range| {
                range["type"] == "integer"
                    && range["minimum"].as_i64().unwrap() <= i64::from(lines)
                    && i64::from(lines) <= range["maximum"].as_i64().unwrap()
            });
            assert_eq!(in_schema, allowed);
            let actions = tool
                .decode(json!({"x": 99, "y": 79, "lines": lines}))
                .unwrap();
            assert_eq!(actions[0].validate((100, 80)).is_ok(), allowed);
            assert!(actions[0].validate((99, 80)).is_err());
            assert!(actions[0].validate((100, 79)).is_err());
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
    fn a_drawing_is_one_gesture_for_each_stroke() {
        let tool = lookup("draw");
        let dot = json!({"points":"4,6","curved":false});
        let line = json!({"points":"4,6 9,2","curved":true});
        assert_eq!(
            tool.decode(json!({"strokes":[line, dot]})).unwrap(),
            [
                Gesture::Draw {
                    points: vec![(4, 6), (9, 2)],
                    curved: true
                },
                Gesture::Draw {
                    points: vec![(4, 6)],
                    curved: false
                },
            ]
        );
        for count in [0, 1, STROKES, STROKES + 1] {
            let args = json!({"strokes":vec![dot.clone(); count]});
            assert_eq!(
                tool.decode(args).is_ok(),
                (1..=STROKES).contains(&count),
                "{count} strokes"
            );
        }
        for count in [0, 1, POINTS, POINTS + 1] {
            let args = json!({"strokes":[{"points":"4,6 ".repeat(count),"curved":false}]});
            let allowed = (1..=POINTS).contains(&count);
            assert_eq!(tool.decode(args).is_ok(), allowed, "{count} points");
            let points = vec![(4, 6); count];
            let stroke = Gesture::Draw {
                points,
                curved: false,
            };
            assert_eq!(stroke.validate((5, 7)).is_ok(), allowed);
        }
        for wrong in [
            json!({"strokes":[["4,6", true]]}),
            json!({"strokes":[{"points":[[4, 6]],"curved":true}]}),
            json!({"strokes":[{"points":"4,6"}]}),
            json!({"strokes":[{"points":"4,6","curved":true,"width":3}]}),
        ] {
            assert!(tool.decode(wrong.clone()).is_err(), "{wrong}");
        }
        for wrong in ["4", "4,6 9", "4,-6", "4,6.5", "4;6", "M4,6", "4,4294967296"] {
            assert!(super::line(wrong).is_err(), "{wrong}");
        }
        for spaced in ["4,6 9,2", " 4, 6  9, 2 ", "4 6 9 2", "4,6,9,2", "4,6\n9,2"] {
            assert_eq!(super::line(spaced).unwrap(), [(4, 6), (9, 2)], "{spaced:?}");
        }
        let stroke = &tool.definition().input_schema["properties"]["strokes"]["items"];
        assert_eq!(stroke["additionalProperties"], false);
        assert_eq!(stroke["required"], json!(["points", "curved"]));
        assert_eq!(stroke["properties"]["points"]["type"], "string");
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
