//! A compact, one-way text projection of the canonical transcript model.
//!
//! [`to_text`] is intended for LLM context, not archival or round trips. It
//! preserves conversational content and compact tool data while discarding
//! replay-only data: message timestamps, usage, stop reasons, reasoning
//! signatures/encrypted payloads, and inline image bytes.
//!
//! [`to_text_fragment`] renders a [`Span`] of the body in the same format,
//! with a `── #N ──` rule numbering each message by its 1-based position in
//! the full session — the same ordinals fragment refs (`<id>#5-12`) use, so
//! what a reader sees is what they can reference.

use std::collections::HashMap;
use std::fmt::Write as _;

use crate::common::{Block, Message, Meta, Role, ToolOutput};
use crate::{Common, Span, Transcript};

/// Render a canonical transcript as compact, LLM-oriented text.
///
/// The format uses short bracketed labels instead of repeating the canonical
/// JSON schema. Tool-call ids are remapped to session-local integers so tool
/// results remain paired without carrying provider-generated identifiers.
#[must_use]
pub fn to_text(transcript: &Transcript<Common>) -> String {
    let mut out = String::new();
    header(&mut out, &transcript.meta);

    let mut tool_ids = HashMap::<&str, usize>::new();
    let mut next_tool_id = 1;
    for message in &transcript.body {
        blocks(&mut out, &mut tool_ids, &mut next_tool_id, message);
    }

    out
}

/// Which roles and heavy block kinds text projections include.
// Four independent switches matching the interactive viewer's toggles.
#[allow(clippy::struct_excessive_bools)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TextFilters {
    pub user: bool,
    pub assistant: bool,
    pub tools: bool,
    pub reasoning: bool,
}

impl Default for TextFilters {
    fn default() -> Self {
        Self {
            user: true,
            assistant: true,
            tools: true,
            reasoning: true,
        }
    }
}

impl TextFilters {
    /// True when every role and block kind is enabled.
    #[must_use]
    pub const fn is_all(self) -> bool {
        self.user && self.assistant && self.tools && self.reasoning
    }

    #[must_use]
    pub const fn shows_role(self, role: Role) -> bool {
        match role {
            Role::User => self.user,
            Role::Assistant => self.assistant,
        }
    }

    #[must_use]
    pub const fn shows_block(self, block: &Block) -> bool {
        match block {
            Block::ToolUse { .. } | Block::ToolResult { .. } => self.tools,
            Block::Thinking { .. } => self.reasoning,
            Block::Text { .. } | Block::Image { .. } | Block::Artifact { .. } => true,
        }
    }

    fn header_value(self) -> String {
        let mut parts = Vec::new();
        if self.user {
            parts.push("user");
        }
        if self.assistant {
            parts.push("assistant");
        }
        if self.tools {
            parts.push("tool");
        }
        if self.reasoning {
            parts.push("reasoning");
        }
        parts.join(",")
    }
}

/// Render `span` of the transcript in [`to_text`]'s format, a `── #N ──`
/// rule before each message carrying its 1-based ordinal in the full body.
/// Partial spans add `fragment=`/`of=` header fields naming the slice.
/// `None` when `span` is out of bounds, mirroring [`Transcript::fragment`].
#[must_use]
pub fn to_text_fragment(transcript: &Transcript<Common>, span: &Span) -> Option<String> {
    to_text_fragment_filtered(transcript, span, TextFilters::default())
}

/// Render `span` in [`to_text`]'s format, keeping only roles and block kinds
/// enabled by `filters`. Messages with nothing left to show are skipped, while
/// surviving messages keep their canonical 1-based ordinals.
#[must_use]
pub fn to_text_fragment_filtered(
    transcript: &Transcript<Common>,
    span: &Span,
    filters: TextFilters,
) -> Option<String> {
    transcript.fragment(span).map(|messages| {
        let mut out = String::new();
        header(&mut out, &transcript.meta);
        let total = transcript.body.len();
        if span.0 != (0..total) {
            field(&mut out, "fragment", &format_span(span));
            field(&mut out, "of", &total.to_string());
        }
        if !filters.is_all() {
            field(&mut out, "roles", &filters.header_value());
        }

        let mut tool_ids = HashMap::<&str, usize>::new();
        let mut next_tool_id = 1;
        for (offset, message) in messages.iter().enumerate() {
            if !filters.shows_role(message.role) {
                continue;
            }
            let visible: Vec<&Block> = message
                .content
                .iter()
                .filter(|b| filters.shows_block(b))
                .collect();
            if visible.is_empty() {
                continue;
            }
            // No trailing newline: `section` supplies the separator, keeping
            // the rule flush against the first label under it.
            let _ = write!(out, "\n── #{} ──", span.0.start + offset + 1);
            blocks_slice(&mut out, &mut tool_ids, &mut next_tool_id, message.role, &visible);
        }
        out
    })
}

/// Render a compact one-line-per-message outline of `span`, showing each
/// visible message's canonical 1-based ordinal, role, tool statistics, and
/// truncated first line so callers can pick `#range` slices cheaply.
#[must_use]
pub fn to_outline_fragment(
    transcript: &Transcript<Common>,
    span: &Span,
    filters: TextFilters,
) -> Option<String> {
    transcript.fragment(span).map(|messages| {
        let mut out = String::new();
        header(&mut out, &transcript.meta);
        let total = transcript.body.len();
        field(&mut out, "messages", &total.to_string());
        if span.0 != (0..total) {
            field(&mut out, "fragment", &format_span(span));
            field(&mut out, "of", &total.to_string());
        }
        if !filters.is_all() {
            field(&mut out, "roles", &filters.header_value());
        }

        let max_ordinal = span.0.end.max(1);
        let num_width = format!("#{max_ordinal}").len();
        let mut wrote_blank = false;

        for (offset, message) in messages.iter().enumerate() {
            if !filters.shows_role(message.role) {
                continue;
            }
            let visible: Vec<&Block> = message
                .content
                .iter()
                .filter(|b| filters.shows_block(b))
                .collect();
            if visible.is_empty() {
                continue;
            }
            if !wrote_blank {
                out.push('\n');
                wrote_blank = true;
            }
            let ordinal = span.0.start + offset + 1;
            let role = outline_role(message.role, &visible);
            let summary = outline_summary(&visible, filters.reasoning);
            let marker = format!("#{ordinal}");
            let _ = writeln!(out, "{marker:<num_width$}  {role:<9}  {summary}");
        }
        out
    })
}

fn outline_role(role: Role, visible: &[&Block]) -> &'static str {
    match role {
        Role::User if visible.iter().all(|b| matches!(b, Block::ToolResult { .. })) => "tool",
        Role::User => "user",
        Role::Assistant => "assistant",
    }
}

fn outline_summary(visible: &[&Block], show_reasoning: bool) -> String {
    let mut tags: Vec<String> = Vec::new();
    let mut has_thinking = false;
    let mut tool_counts: Vec<(String, usize)> = Vec::new();
    let mut ok_results = 0usize;
    let mut err_results = 0usize;
    let mut images = 0usize;
    let mut artifacts: Vec<String> = Vec::new();
    let mut first_text: Option<&str> = None;
    let mut first_thinking: Option<&str> = None;

    for block in visible {
        match block {
            Block::Text { text } => {
                if first_text.is_none() && !text.trim().is_empty() {
                    first_text = Some(text.as_str());
                }
            }
            Block::Thinking { text, .. } => {
                has_thinking = true;
                if show_reasoning && first_thinking.is_none() && !text.trim().is_empty() {
                    first_thinking = Some(text.as_str());
                }
            }
            Block::ToolUse { tool, .. } => {
                let name = one_line_scrub(&tool.to_canonical().0);
                if let Some((_, count)) = tool_counts.iter_mut().find(|(n, _)| *n == name) {
                    *count += 1;
                } else {
                    tool_counts.push((name, 1));
                }
            }
            Block::ToolResult { is_error, .. } => {
                if *is_error {
                    err_results += 1;
                } else {
                    ok_results += 1;
                }
            }
            Block::Image { .. } => images += 1,
            Block::Artifact { artifact } => artifacts.push(one_line_scrub(&artifact.name)),
        }
    }

    if has_thinking {
        tags.push("[thinking]".to_string());
    }
    if !tool_counts.is_empty() {
        let items: Vec<String> = tool_counts
            .into_iter()
            .map(|(name, count)| {
                if count > 1 {
                    format!("{name}×{count}")
                } else {
                    name
                }
            })
            .collect();
        tags.push(format!("[tools: {}]", items.join(", ")));
    }
    match (ok_results, err_results) {
        (0, 0) => {}
        (ok, 0) => tags.push(format!("[results: {ok} ok]")),
        (0, err) => tags.push(format!("[results: {err} err]")),
        (ok, err) => tags.push(format!("[results: {ok} ok, {err} err]")),
    }
    if images == 1 {
        tags.push("[image]".to_string());
    } else if images > 1 {
        tags.push(format!("[image×{images}]"));
    }
    if artifacts.len() == 1 {
        tags.push(format!("[artifact: {}]", artifacts[0]));
    } else if artifacts.len() > 1 {
        tags.push(format!("[artifacts: {}]", artifacts.len()));
    }

    let snippet = first_text
        .map(|s| truncate_chars(&one_line_scrub(s), 100))
        .or_else(|| first_thinking.map(|s| truncate_chars(&one_line_scrub(s), 80)));

    match (tags.is_empty(), snippet) {
        (true, Some(s)) => s,
        (false, Some(s)) if !s.is_empty() => format!("{} {s}", tags.join(" ")),
        (false, _) => tags.join(" "),
        (true, None) => String::new(),
    }
}

fn one_line_scrub(value: &str) -> String {
    value
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect()
}

fn truncate_chars(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        text.to_string()
    } else {
        let mut out: String = text.chars().take(max.saturating_sub(1)).collect();
        out.push('…');
        out
    }
}

/// Human-facing `#a-b` (`#a` for a single message) for a resolved span.
fn format_span(span: &Span) -> String {
    match span.0.len() {
        1 => format!("#{}", span.0.start + 1),
        _ => format!("#{}-{}", span.0.start + 1, span.0.end),
    }
}

fn header(out: &mut String, meta: &Meta) {
    out.push_str("[session]\n");
    field(out, "id", &meta.id);
    field(out, "started", &meta.timestamp.to_rfc3339());
    optional_field(out, "title", meta.title.as_deref());
    optional_field(out, "cwd", meta.cwd.as_deref());
    optional_field(out, "branch", meta.git_branch.as_deref());
    optional_field(out, "model", meta.model.as_deref());
}

/// Render one message's blocks. The tool-id map is threaded across calls so
/// `[tool N …]`/`[result N]` stay paired over the whole render.
fn blocks<'a>(
    out: &mut String,
    tool_ids: &mut HashMap<&'a str, usize>,
    next_tool_id: &mut usize,
    message: &'a Message,
) {
    let refs: Vec<&'a Block> = message.content.iter().collect();
    blocks_slice(out, tool_ids, next_tool_id, message.role, &refs);
}

fn blocks_slice<'a>(
    out: &mut String,
    tool_ids: &mut HashMap<&'a str, usize>,
    next_tool_id: &mut usize,
    role: Role,
    blocks: &[&'a Block],
) {
    for &block in blocks {
        match block {
            Block::Text { text } => {
                let label = match role {
                    Role::User => "user",
                    Role::Assistant => "assistant",
                };
                section(out, label, text);
            }
            Block::Thinking { text, .. } => section(out, "thinking", text),
            Block::ToolUse { id, tool } => {
                let short_id = short_tool_id(tool_ids, next_tool_id, id);
                let (name, input) = tool.to_canonical();
                // A tool invoked with no arguments — a bare slash command,
                // say — renders as its label alone rather than a stray `{}`.
                let body = match &input {
                    serde_json::Value::Null => String::new(),
                    serde_json::Value::Object(map) if map.is_empty() => String::new(),
                    input => input.to_string(),
                };
                section(out, &format!("tool {short_id} {}", one_line(&name)), &body);
            }
            Block::ToolResult {
                tool_use_id,
                content,
                is_error,
            } => {
                let short_id = short_tool_id(tool_ids, next_tool_id, tool_use_id);
                let error = if *is_error { " error" } else { "" };
                let label = format!("result {short_id}{error}");
                match content {
                    ToolOutput::Text(text) => section(out, &label, text),
                    ToolOutput::Json(value) => section(out, &label, &value.to_string()),
                }
            }
            Block::Image { source } => section(
                out,
                &format!("image {} omitted", one_line(&source.media_type)),
                "",
            ),
            Block::Artifact { artifact } => {
                let location = match &artifact.source {
                    crate::common::ArtifactSource::Path { path, .. } => path.as_str(),
                    crate::common::ArtifactSource::Text { text, .. } => text.as_str(),
                    crate::common::ArtifactSource::Base64 { .. } => "binary data omitted",
                };
                section(
                    out,
                    &format!("artifact {}", one_line(&artifact.name)),
                    location,
                );
            }
        }
    }
}

fn field(out: &mut String, name: &str, value: &str) {
    let _ = writeln!(out, "{name}={}", one_line(value));
}

fn optional_field(out: &mut String, name: &str, value: Option<&str>) {
    if let Some(value) = value.filter(|value| !value.is_empty()) {
        field(out, name, value);
    }
}

fn one_line(value: &str) -> String {
    value.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn section(out: &mut String, label: &str, text: &str) {
    if !out.ends_with("\n\n") {
        out.push('\n');
    }
    let _ = writeln!(out, "[{label}]");
    out.push_str(text);
    if !text.ends_with('\n') {
        out.push('\n');
    }
}

fn short_tool_id<'a>(
    ids: &mut HashMap<&'a str, usize>,
    next_id: &mut usize,
    provider_id: &'a str,
) -> usize {
    *ids.entry(provider_id).or_insert_with(|| {
        let id = *next_id;
        *next_id += 1;
        id
    })
}

#[cfg(test)]
mod tests {
    use chrono::{DateTime, Utc};
    use serde_json::json;

    use super::*;
    use crate::common::{ImageSource, Message, Meta, StopReason, Tool, Usage};

    fn transcript(body: Vec<Message>) -> Transcript<Common> {
        Transcript::new(
            Meta {
                id: "provider-session-id".into(),
                timestamp: DateTime::<Utc>::UNIX_EPOCH,
                cwd: Some("/work/project".into()),
                git_branch: Some("main".into()),
                title: Some("Fix the parser".into()),
                cli_version: Some("9.9.9".into()),
                model: Some("model-name".into()),
                lineage: None,
            },
            body,
        )
    }

    fn message(role: Role, content: Vec<Block>) -> Message {
        Message {
            role,
            content,
            timestamp: DateTime::<Utc>::UNIX_EPOCH,
            model: None,
            stop_reason: Some(StopReason::EndTurn),
            usage: Some(Usage {
                input_tokens: 100,
                output_tokens: 20,
                cache_read_input_tokens: None,
                cache_creation_input_tokens: None,
            }),
        }
    }

    #[test]
    fn renders_conversation_and_omits_replay_only_data() {
        let rendered = to_text(&transcript(vec![
            message(
                Role::User,
                vec![Block::Text {
                    text: "Please fix it.".into(),
                }],
            ),
            message(
                Role::Assistant,
                vec![
                    Block::Thinking {
                        text: "I should inspect the file.".into(),
                        signature: Some("large-signature".into()),
                        encrypted: Some("large-encrypted-payload".into()),
                    },
                    Block::Text {
                        text: "I found the issue.".into(),
                    },
                    Block::Image {
                        source: ImageSource {
                            source_type: "base64".into(),
                            media_type: "image/png".into(),
                            data: "large-base64-payload".into(),
                        },
                    },
                ],
            ),
        ]));

        assert!(rendered.contains("[user]\nPlease fix it."));
        assert!(rendered.contains("[thinking]\nI should inspect the file."));
        assert!(rendered.contains("[assistant]\nI found the issue."));
        assert!(rendered.contains("[image image/png omitted]"));
        assert!(!rendered.contains("large-signature"));
        assert!(!rendered.contains("large-encrypted-payload"));
        assert!(!rendered.contains("large-base64-payload"));
        assert!(!rendered.contains("input_tokens"));
        assert!(!rendered.contains("cli_version"));
    }

    #[test]
    fn compacts_tool_json_and_shortens_provider_ids() {
        let rendered = to_text(&transcript(vec![
            message(
                Role::Assistant,
                vec![Block::ToolUse {
                    id: "provider-generated-tool-id-with-many-tokens".into(),
                    tool: Tool::Read {
                        file_path: "src/lib.rs".into(),
                        offset: None,
                        limit: Some(20),
                    },
                }],
            ),
            message(
                Role::User,
                vec![Block::ToolResult {
                    tool_use_id: "provider-generated-tool-id-with-many-tokens".into(),
                    content: ToolOutput::Json(json!({"lines": ["one", "two"]})),
                    is_error: false,
                }],
            ),
        ]));

        assert!(rendered.contains("[tool 1 Read]\n{\"file_path\":\"src/lib.rs\",\"limit\":20}"));
        assert!(rendered.contains("[result 1]\n{\"lines\":[\"one\",\"two\"]}"));
        assert!(!rendered.contains("provider-generated-tool-id-with-many-tokens"));
    }

    #[test]
    fn unmatched_results_still_receive_stable_short_ids() {
        let rendered = to_text(&transcript(vec![message(
            Role::User,
            vec![
                Block::ToolResult {
                    tool_use_id: "second".into(),
                    content: ToolOutput::Text("failed".into()),
                    is_error: true,
                },
                Block::ToolResult {
                    tool_use_id: "second".into(),
                    content: ToolOutput::Text("again".into()),
                    is_error: false,
                },
            ],
        )]));

        assert!(rendered.contains("[result 1 error]\nfailed"));
        assert!(rendered.contains("[result 1]\nagain"));
    }

    fn three_messages() -> Transcript<Common> {
        transcript(vec![
            message(
                Role::User,
                vec![Block::Text {
                    text: "first".into(),
                }],
            ),
            message(
                Role::Assistant,
                vec![Block::Text {
                    text: "second".into(),
                }],
            ),
            message(
                Role::User,
                vec![Block::Text {
                    text: "third".into(),
                }],
            ),
        ])
    }

    #[test]
    fn fragment_numbers_messages_with_full_session_ordinals() {
        let full = to_text_fragment(&three_messages(), &Span(0..3)).unwrap();
        assert!(full.contains("── #1 ──\n[user]\nfirst"));
        assert!(full.contains("── #3 ──\n[user]\nthird"));
        assert!(!full.contains("fragment="));

        let partial = to_text_fragment(&three_messages(), &Span(1..3)).unwrap();
        assert!(partial.contains("fragment=#2-3"));
        assert!(partial.contains("of=3"));
        assert!(partial.contains("── #2 ──\n[assistant]\nsecond"));
        assert!(!partial.contains("first"));

        let single = to_text_fragment(&three_messages(), &Span(1..2)).unwrap();
        assert!(single.contains("fragment=#2\n"));

        assert!(to_text_fragment(&three_messages(), &Span(1..4)).is_none());
    }

    #[test]
    fn fragment_tool_ids_stay_paired_across_messages() {
        let rendered = to_text_fragment(
            &transcript(vec![
                message(
                    Role::Assistant,
                    vec![Block::ToolUse {
                        id: "provider-a".into(),
                        tool: Tool::Raw {
                            tool_name: "Bash".into(),
                            input: json!({"command": "ls"}),
                        },
                    }],
                ),
                message(
                    Role::User,
                    vec![Block::ToolResult {
                        tool_use_id: "provider-a".into(),
                        content: ToolOutput::Text("ok".into()),
                        is_error: false,
                    }],
                ),
            ]),
            &Span(0..2),
        )
        .unwrap();

        assert!(rendered.contains("[tool 1 Bash]"));
        assert!(rendered.contains("[result 1]\nok"));
        assert!(!rendered.contains("provider-a"));
    }


    #[test]
    fn outline_and_roles_filter_preserve_canonical_ordinals() {
        let t = transcript(vec![
            message(
                Role::User,
                vec![Block::Text {
                    text: "Check the build failure".into(),
                }],
            ),
            message(
                Role::Assistant,
                vec![
                    Block::Thinking {
                        text: "Need to inspect logs".into(),
                        signature: None,
                        encrypted: None,
                    },
                    Block::Text {
                        text: "Running checks.".into(),
                    },
                    Block::ToolUse {
                        id: "c1".into(),
                        tool: Tool::Read {
                            file_path: "a.rs".into(),
                            offset: None,
                            limit: None,
                        },
                    },
                    Block::ToolUse {
                        id: "c2".into(),
                        tool: Tool::Read {
                            file_path: "b.rs".into(),
                            offset: None,
                            limit: None,
                        },
                    },
                    Block::ToolUse {
                        id: "c3".into(),
                        tool: Tool::Bash {
                            command: "cargo test".into(),
                            workdir: None,
                            timeout_ms: None,
                            description: None,
                            run_in_background: false,
                        },
                    },
                ],
            ),
            message(
                Role::User,
                vec![
                    Block::ToolResult {
                        tool_use_id: "c1".into(),
                        content: ToolOutput::Text("huge file contents".into()),
                        is_error: false,
                    },
                    Block::ToolResult {
                        tool_use_id: "c2".into(),
                        content: ToolOutput::Text("ok".into()),
                        is_error: false,
                    },
                    Block::ToolResult {
                        tool_use_id: "c3".into(),
                        content: ToolOutput::Text("boom".into()),
                        is_error: true,
                    },
                ],
            ),
            message(
                Role::Assistant,
                vec![Block::Text {
                    text: "Found and fixed the bug.".into(),
                }],
            ),
        ]);

        let outline = to_outline_fragment(&t, &Span(0..4), TextFilters::default()).unwrap();
        assert!(outline.contains("#1  user       Check the build failure"));
        assert!(outline.contains("#2  assistant  [thinking] [tools: Read×2, Bash] Running checks."));
        assert!(outline.contains("#3  tool       [results: 2 ok, 1 err]"));
        assert!(outline.contains("#4  assistant  Found and fixed the bug."));
        assert!(!outline.contains("huge file contents"));

        let ua = TextFilters {
            user: true,
            assistant: true,
            tools: false,
            reasoning: false,
        };
        let filtered = to_text_fragment_filtered(&t, &Span(0..4), ua).unwrap();
        assert!(filtered.contains("roles=user,assistant"));
        assert!(filtered.contains("── #1 ──"));
        assert!(filtered.contains("── #2 ──"));
        assert!(!filtered.contains("── #3 ──"));
        assert!(filtered.contains("── #4 ──"));
        assert!(!filtered.contains("Need to inspect logs"));
        assert!(!filtered.contains("[tool "));
        assert!(!filtered.contains("huge file contents"));

        let partial_outline = to_outline_fragment(&t, &Span(1..4), ua).unwrap();
        assert!(partial_outline.contains("fragment=#2-4"));
        assert!(partial_outline.contains("#2  assistant  Running checks."));
        assert!(!partial_outline.contains("#3"));
        assert!(partial_outline.contains("#4  assistant  Found and fixed the bug."));
    }
}
