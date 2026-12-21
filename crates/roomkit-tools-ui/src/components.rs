//! The model-facing language is deliberately smaller than the wire catalog.
use std::collections::{BTreeMap, BTreeSet};

use roomkit_tools_core::ToolError;
use schemars::JsonSchema;
use serde::Deserialize;

use super::invalid;

/// Icons available in the local renderer.
#[derive(Clone, Copy, Debug, Default, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum UiIcon {
    /// A date or duration.
    Calendar,
    /// A place.
    Location,
    /// People.
    Person,
    /// A price or budget.
    Payment,
    /// A home or lodging.
    Home,
    /// A highlight.
    Star,
    /// An included item.
    Check,
    /// General information.
    #[default]
    Info,
}

/// A label and its value, shown as a tile or a detail row.
#[derive(Clone, Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct UiFact {
    /// Short label.
    pub label: String,
    /// Short value for metrics, or one sentence for details.
    pub value: String,
    /// Local symbol.
    #[serde(default)]
    pub icon: UiIcon,
}

/// A locally selectable page.
#[derive(Clone, Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct UiTab {
    /// Short tab label.
    pub title: String,
    /// ID of a separate component, often a details card.
    pub child: String,
}

/// Flat layout nodes. The host supplies the catalog, data paths and events.
#[derive(Clone, Debug, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum UiComponent {
    /// A vertical group.
    Column {
        /// Unique component ID.
        id: String,
        /// Child IDs in display order.
        children: Vec<String>,
    },
    /// A horizontal group.
    Row {
        /// Unique component ID.
        id: String,
        /// Child IDs in display order.
        children: Vec<String>,
    },
    /// Frame one node or group.
    Card {
        /// Unique component ID.
        id: String,
        /// Child ID.
        child: String,
    },
    /// A large photograph from the host's local catalog.
    Image {
        /// Unique component ID.
        id: String,
        /// Host-provided asset key, never a URL or path.
        asset: String,
        /// Accessible alternative to the image.
        description: String,
    },
    /// Switch between pages without submitting a reply.
    Tabs {
        /// Unique component ID.
        id: String,
        /// One component per tab. Declare the child nodes in components.
        #[schemars(length(min = 1, max = 10))]
        tabs: Vec<UiTab>,
    },
    /// A row of compact summary cards with icons.
    Metrics {
        /// Unique component ID.
        id: String,
        /// Up to four key figures, each with a very short value.
        #[schemars(length(min = 1, max = 4))]
        items: Vec<UiFact>,
    },
    /// A card with a vertical list of labeled rows with icons.
    Details {
        /// Unique component ID.
        id: String,
        /// Up to eight steps, entries or recommendations.
        #[schemars(length(min = 1, max = 8))]
        items: Vec<UiFact>,
    },
    /// Display text. Start a short heading with "# " or "## ".
    Text {
        /// Unique component ID.
        id: String,
        /// At most 2048 bytes.
        text: String,
    },
    /// A free-text response, initially empty.
    TextField {
        /// Unique component ID.
        id: String,
        /// Visible label.
        #[serde(default)]
        #[schemars(!default)]
        label: String,
    },
    /// A yes/no choice, initially unchecked.
    CheckBox {
        /// Unique component ID.
        id: String,
        /// Visible label.
        #[serde(default)]
        #[schemars(!default)]
        label: String,
    },
    /// A set of selectable chips. The reply is a list of selected strings.
    ChoicePicker {
        /// Unique component ID.
        id: String,
        /// Required question shown above the choices, even with a separate heading.
        #[serde(default)]
        #[schemars(!default)]
        label: String,
        /// Distinct short choices, also used as their values.
        #[schemars(length(min = 2, max = 12))]
        options: Vec<String>,
        /// Allow several selections.
        #[serde(default)]
        multiple: bool,
    },
    /// Submit a user response. The button ID names the choice.
    Button {
        /// Unique component ID.
        id: String,
        /// Visible label.
        #[serde(default)]
        #[schemars(!default)]
        label: String,
        /// IDs of text fields, check boxes or choice pickers to include.
        #[serde(default)]
        fields: Vec<String>,
    },
}

pub(super) fn identifier(id: &str, limit: usize) -> bool {
    !id.is_empty()
        && id.len() <= limit
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
}

impl UiComponent {
    pub(super) fn id(&self) -> &str {
        match self {
            Self::Column { id, .. }
            | Self::Row { id, .. }
            | Self::Card { id, .. }
            | Self::Image { id, .. }
            | Self::Tabs { id, .. }
            | Self::Metrics { id, .. }
            | Self::Details { id, .. }
            | Self::Text { id, .. }
            | Self::TextField { id, .. }
            | Self::CheckBox { id, .. }
            | Self::ChoicePicker { id, .. }
            | Self::Button { id, .. } => id,
        }
    }

    fn children(&self) -> Vec<&str> {
        match self {
            Self::Row { children, .. } | Self::Column { children, .. } => {
                children.iter().map(String::as_str).collect()
            }
            Self::Card { child, .. } => vec![child],
            Self::Tabs { tabs, .. } => tabs.iter().map(|tab| tab.child.as_str()).collect(),
            Self::Image { .. }
            | Self::Metrics { .. }
            | Self::Details { .. }
            | Self::Text { .. }
            | Self::TextField { .. }
            | Self::CheckBox { .. }
            | Self::ChoicePicker { .. }
            | Self::Button { .. } => vec![],
        }
    }

    fn validate(&self, implicit_column: bool) -> Result<(), ToolError> {
        if !identifier(self.id(), 48)
            || matches!(
                self.id(),
                "revision" | "__proto__" | "prototype" | "constructor"
            )
        {
            return Err(invalid("Invalid or reserved component ID"));
        }
        // Keep labels required in the tool schema. Decode omissions here so the
        // model can fix a named control without guessing which argument failed.
        let label = match self {
            Self::Column { children, .. } | Self::Row { children, .. } => {
                if children.is_empty() || children.len() > 63 {
                    return Err(invalid("Groups need 1 to 63 child IDs"));
                }
                return Ok(());
            }
            Self::Card { .. } => return Ok(()),
            Self::Image {
                asset, description, ..
            } => {
                if !identifier(asset, 64) || !valid_text(description, 256) {
                    return Err(invalid(
                        "Use a local image key (1-64 ASCII letters, digits, _ or -) and a description up to 256 bytes",
                    ));
                }
                return Ok(());
            }
            Self::Tabs { tabs, .. } => {
                if !(1..=10).contains(&tabs.len()) || tabs.iter().any(|t| !valid_text(&t.title, 64))
                {
                    return Err(invalid("Provide 1 to 10 tabs with titles up to 64 bytes"));
                }
                return Ok(());
            }
            Self::Metrics { items, .. } | Self::Details { items, .. } => {
                let (count, length) = if matches!(self, Self::Metrics { .. }) {
                    (4, 64)
                } else {
                    (8, 512)
                };
                if !(1..=count).contains(&items.len())
                    || items
                        .iter()
                        .any(|f| !valid_text(&f.label, 96) || !valid_text(&f.value, length))
                {
                    return Err(invalid(&format!(
                        "Expected 1 to {count} items with labels up to 96 bytes and values up to {length} bytes"
                    )));
                }
                return Ok(());
            }
            Self::ChoicePicker { label, options, .. } => {
                let mut seen = BTreeSet::new();
                if !(2..=12).contains(&options.len())
                    || options
                        .iter()
                        .any(|s| !valid_text(s, 80) || !seen.insert(s))
                {
                    return Err(invalid(
                        "Provide 2 to 12 distinct choices up to 80 bytes each",
                    ));
                }
                // The implicit column can supply a missing question once its
                // top-level children are known.
                if implicit_column && label.is_empty() {
                    return Ok(());
                }
                label
            }
            Self::Text { text, .. } => {
                if !valid_text(text, 2048) {
                    return Err(invalid("Expected nonempty text up to 2048 bytes"));
                }
                return Ok(());
            }
            Self::TextField { label, .. }
            | Self::CheckBox { label, .. }
            | Self::Button { label, .. } => label,
        };
        if label.len() > 128 {
            return Err(invalid(&format!(
                "Component {} label is {} UTF-8 bytes. Shorten it to 128 bytes or less and put extra instructions in a separate text component.",
                self.id(),
                label.len()
            )));
        }
        if !valid_text(label, 128) {
            return Err(label_error(self.id()));
        }
        Ok(())
    }
}

fn valid_text(text: &str, limit: usize) -> bool {
    text.len() <= limit && !text.trim().is_empty() && !text.contains('\0')
}

fn label_error(id: &str) -> ToolError {
    invalid(&format!(
        "Component {id} needs a nonempty label (up to 128 bytes). Add label to that component and resend the request."
    ))
}

// Some models put the question in a section heading instead of the picker.
// Only reuse adjacent top-level siblings in a fresh, implicitly ordered layout.
// A patch or a nested layout has no such guarantee about declaration order.
fn label_choices(nodes: &mut [UiComponent], children: &[String]) -> Result<(), ToolError> {
    let mut heading: Option<&str> = None;
    for node in nodes {
        if let UiComponent::ChoicePicker { id, label, .. } = node
            && label.is_empty()
        {
            let question = heading
                .filter(|s| {
                    valid_text(s, 128) && !s.contains(['\n', '\r']) && children.contains(id)
                })
                .ok_or_else(|| label_error(id))?;
            question.clone_into(label);
        }
        heading = if let UiComponent::Text { id, text } = node
            && children.contains(id)
        {
            text.strip_prefix("## ")
        } else {
            None
        };
    }
    Ok(())
}

pub(super) struct Tree(pub(super) BTreeMap<String, UiComponent>);

impl Tree {
    pub(super) fn build(
        previous: Option<&Self>,
        mut nodes: Vec<UiComponent>,
    ) -> Result<Self, ToolError> {
        if !(1..=64).contains(&nodes.len()) {
            return Err(invalid("Expected 1 to 64 UI components"));
        }
        let implicit_column = previous.is_none() && nodes.iter().all(|node| node.id() != "root");
        for node in &nodes {
            node.validate(implicit_column)?;
        }
        // For a complete layout, only top-level nodes need the implicit parent.
        // Button fields are bindings, not children. A patch never infers links.
        if implicit_column {
            if nodes.len() > 63 {
                return Err(invalid("An automatic root leaves room for 63 components"));
            }
            let nested: BTreeSet<_> = nodes.iter().flat_map(UiComponent::children).collect();
            let children: Vec<_> = nodes
                .iter()
                .map(UiComponent::id)
                .filter(|id| !nested.contains(*id))
                .map(str::to_owned)
                .collect();
            if children.is_empty() {
                return Err(invalid("Cycle in layout. No top-level component found."));
            }
            label_choices(&mut nodes, &children)?;
            nodes.push(UiComponent::Column {
                id: "root".into(),
                children,
            });
        }
        let mut merged = previous.map(|t| t.0.clone()).unwrap_or_default();
        let mut changed = BTreeSet::new();
        for node in nodes {
            let id = node.id().to_owned();
            if !changed.insert(id.clone()) {
                return Err(invalid(&format!("Duplicate component ID: {id}")));
            }
            merged.insert(id, node);
        }
        // Walk only from root. Old subtrees unlinked by the patch are discarded.
        let mut live = BTreeSet::new();
        let mut todo = vec![("root", 1)];
        while let Some((id, depth)) = todo.pop() {
            if depth > 8 || live.len() >= 64 {
                return Err(ToolError::LimitExceeded(
                    "UI exceeds 8 levels or 64 nodes".into(),
                ));
            }
            if !live.insert(id.to_owned()) {
                return Err(invalid(&format!("Repeated child or cycle at {id}")));
            }
            if !identifier(id, 48) {
                return Err(invalid("A child must reference a valid component ID"));
            }
            let node = merged.get(id).ok_or_else(|| {
                invalid(&format!(
                    "Missing component {id}. Resend all changes together, defining {id} or removing its reference. No changes applied."
                ))
            })?;
            todo.extend(node.children().into_iter().map(|s| (s, depth + 1)));
        }
        if let Some(id) = changed.difference(&live).next() {
            let hint = if previous.is_some() {
                "For a new screen resend update_ui with replace=true and all components in order, omitting root. For a patch include the parent with updated children."
            } else {
                "Omit root for an automatic column, or link every component exactly once from root."
            };
            return Err(invalid(&format!(
                "Unlinked component {id}. No changes applied. {hint}"
            )));
        }
        merged.retain(|id, _| live.contains(id));
        for component in merged.values() {
            if let UiComponent::Button { fields, .. } = component {
                let mut seen = BTreeSet::new();
                for field in fields {
                    if !seen.insert(field)
                        || !matches!(
                            merged.get(field),
                            Some(
                                UiComponent::CheckBox { .. }
                                    | UiComponent::TextField { .. }
                                    | UiComponent::ChoicePicker { .. }
                            )
                        )
                    {
                        return Err(invalid("Button fields must be distinct, visible input IDs"));
                    }
                }
            }
        }
        Ok(Self(merged))
    }
}
