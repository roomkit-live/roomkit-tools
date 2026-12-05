//! Coding-agent memory presentation and optional conversation recall.
use std::future::Future;
pub trait HistoryLookup: Clone + Send + Sync + 'static {
    fn lookup(
        &self,
        query: Option<&str>,
        reference: Option<&str>,
        allowance: usize,
    ) -> impl Future<Output = Result<String, roomkit_ai::ToolError>> + Send;
}
pub type TitleCache = std::sync::Arc<tokio::sync::Mutex<Option<(String, Vec<String>)>>>;
use roomkit::model::Metadata;
use roomkit_ai::{AiTool, Tool, ToolError, ToolFuture, ToolResult};
use roomkit_tools_memory::MemoryResult;
use serde_json::json;

pub struct RecallTool<H> {
    pub titles_by_turn: TitleCache,
    pub history: Option<H>,
    pub inner: roomkit_tools_roomkit::Memory,
    pub allowance: usize,
}
impl<H: HistoryLookup> Tool for RecallTool<H> {
    fn definition(&self) -> AiTool {
        let mut tool = self.inner.definition();
        if self.history.is_some() {
            tool.description = format!(
                "Recall earlier discussions with action history. Use a topic keyword in query, then read the match with action read and its session#message in reference. {}",
                tool.description
            );
            tool.parameters["properties"]["action"]["description"] = json!(
                "history searches conversations. read takes a conversation reference or a note id. search, save and forget operate on notes."
            );
            tool.parameters["properties"]["query"]["description"] = json!(
                "For history use one or two distinctive topic words. For note search omit to list titles."
            );
            tool.parameters["properties"]["reference"] = json!({"type":["string","null"],"description":"Read nearby messages with this session#message citation from history. Omit id and query."});
            if let Some(actions) = tool.parameters["$defs"]["Action"]["enum"].as_array_mut() {
                actions.insert(0, json!("history"));
            }
        }
        tool
    }
    fn handler(&self, name: String, mut arguments: Metadata) -> ToolFuture {
        let action = arguments.get("action").and_then(|v| v.as_str());
        let read_reference =
            action == Some("read") && arguments.get("reference").is_some_and(|v| !v.is_null());
        if action == Some("history") || read_reference {
            return self.history_call(arguments);
        }
        let invalidate =
            matches!(action, Some("save" | "forget")).then(|| self.titles_by_turn.clone());
        let suggest_history = self.history.is_some() && action == Some("search");
        // A note read by its ID says what a read leaves out of it.
        let fit = if action == Some("read") {
            note_excerpt
        } else {
            excerpt
        };
        if arguments.remove("reference").is_some_and(|v| !v.is_null()) {
            return Box::pin(async {
                Err(ToolError::refused(
                    "Use action read with a conversation reference.",
                ))
            });
        }
        let call = self.inner.handler(name, arguments);
        let allowance = self.allowance;
        Box::pin(async move {
            let result = call.await?;
            if let Some(cache) = invalidate {
                cache.lock().await.take();
            }
            let ToolResult::Text(ref raw) = result else {
                return Ok(result);
            };
            let notes: MemoryResult =
                serde_json::from_str(raw).map_err(|e| roomkit_ai::ToolError::raised(&e))?;
            let rows = listed(notes);
            let text = if rows.is_empty() && suggest_history {
                r#"No saved notes matched. To find a past discussion, use memory with {"action":"history","query":"<distinctive topic word>"}."#.into()
            } else if rows.is_empty() {
                "No matching project notes".into()
            } else {
                rows.join("\n")
            };
            Ok(fit(&text, allowance).into())
        })
    }
}

/// The notes of a result, each on the line that names it, then its text
/// when the result holds it.
fn listed(notes: MemoryResult) -> Vec<String> {
    let row = |note: roomkit_tools_memory::MemoryNote| {
        let header = format!("{} [{}] {}", note.id, note.revision, note.title);
        match note.text {
            Some(body) => format!("{header}\n{body}"),
            None => header,
        }
    };
    notes.notes.into_iter().map(row).collect()
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Lookup {
    query: Option<String>,
    reference: Option<String>,
}

impl<H: HistoryLookup> RecallTool<H> {
    fn history_call(&self, arguments: Metadata) -> ToolFuture {
        let history = self.history.clone();
        let allowance = self.allowance;
        Box::pin(async move {
            let history = history
                .ok_or_else(|| ToolError::refused("Conversation history is unavailable here."))?;
            let mut fields = arguments;
            fields.remove("action");
            fields.retain(|_, value| !value.is_null());
            let lookup: Lookup = serde_json::from_value(fields.into()).map_err(|_| {
                ToolError::refused("History accepts a topic query or a session#message reference.")
            })?;
            let text = history
                .lookup(
                    lookup.query.as_deref(),
                    lookup.reference.as_deref(),
                    allowance,
                )
                .await?;
            Ok(excerpt(&text, allowance).into())
        })
    }
}

/// RoomKit estimates one token per four code points, plus one.
pub fn excerpt(text: &str, budget: usize) -> String {
    clip_chars(text, budget.saturating_mul(4).saturating_sub(1))
}

/// What a note's excerpt ends with, around the count of the characters it
/// leaves out.
const CUT_OPEN: &str = "…\n[This note is cut here: ";
const CUT_CLOSE: &str = " more characters are not shown. Saving this text back would lose them.]";

/// What `text` shows of a note and how many characters it leaves out, when
/// it is a note's excerpt.
pub fn cut(text: &str) -> Option<(&str, usize)> {
    let (shown, counted) = text.rsplit_once(CUT_OPEN)?;
    let count = counted.strip_suffix(CUT_CLOSE)?;
    if count.starts_with('0') || !count.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let left_out = count.parse().ok()?;
    Some((shown, left_out))
}

/// A note read by its ID, within `budget` tokens. One that does not fit
/// ends by saying how much it leaves out: a save replaces the note with the
/// text it is given, and an agent saving back what it read would cut the
/// note there. An excerpt fitted again counts what both cuts leave out, and
/// a budget too small to say so shows nothing of the note.
pub fn note_excerpt(text: &str, budget: usize) -> String {
    let limit = budget.saturating_mul(4).saturating_sub(1);
    if text.char_indices().nth(limit).is_none() {
        return text.into();
    }
    let (shown, already) = cut(text).unwrap_or((text, 0));
    let visible = shown.chars().count();
    let whole = visible.saturating_add(already);
    let notice = |left_out: usize| format!("{CUT_OPEN}{left_out}{CUT_CLOSE}");
    // The count it states is at most as long as the whole's.
    let room = limit
        .saturating_sub(notice(whole).chars().count())
        .min(visible);
    if room == 0 {
        return String::new();
    }
    let mut kept: String = shown.chars().take(room).collect();
    kept.push_str(&notice(whole - room));
    kept
}

pub fn clip_chars(text: &str, limit: usize) -> String {
    if limit == 0 {
        return String::new();
    }
    if text.char_indices().nth(limit).is_none() {
        return text.into();
    }
    let mut kept: String = text.chars().take(limit.saturating_sub(1)).collect();
    kept.push('…');
    kept
}
