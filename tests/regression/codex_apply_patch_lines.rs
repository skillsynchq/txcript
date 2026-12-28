//! Issue #113: the Codex `apply_patch` reader turns a lone single-hunk
//! update into an `Edit`, but it dropped two kinds of line that Codex's own
//! parser (`codex-rs/apply-patch/src/streaming_parser.rs`) accepts.
//!
//! - A completely empty line inside a hunk is a blank context line for
//!   Codex. The reader skipped it because it has no ` `, `-` or `+` prefix,
//!   so `import os` / blank / `x = 1` became `old_string` "import os\nx = 1".
//! - Codex lets the first change in a file come without an `@@` line. The
//!   reader treated those lines as envelope noise, so a patch with one change
//!   before the first `@@` and one after it became an `Edit` holding only the
//!   second change.
//!
//! Empty lines right after `*** End of File` are skipped by Codex and are
//! not context.

use serde_json::json;
use txcript::common::{Block, Tool};
use txcript::harness::codex;
use txcript::{Codec, TextCodec};

fn tool_for(patch: &str) -> Tool {
    let source = [
        json!({"type": "session_meta", "payload": {"id": "patch-lines", "cwd": "/work/repo"}}),
        json!({"type": "response_item", "payload": {"type": "message", "role": "user", "content": [{"type": "input_text", "text": "edit it"}]}}),
        json!({"type": "response_item", "payload": {"type": "custom_tool_call", "status": "completed", "call_id": "call-1", "name": "apply_patch", "input": patch}}),
        json!({"type": "response_item", "payload": {"type": "custom_tool_call_output", "call_id": "call-1", "output": "Success."}}),
    ]
    .map(|mut line| {
        line["timestamp"] = json!("2026-12-01T00:00:00.000Z");
        line.to_string()
    })
    .join("\n");
    let common = codex::Codex::to_common(&codex::Codex::from_text(&source).unwrap()).unwrap();
    common
        .body
        .iter()
        .flat_map(|m| &m.content)
        .find_map(|b| match b {
            Block::ToolUse { tool, .. } => Some(tool.clone()),
            _ => None,
        })
        .expect("tool call")
}

fn edit(old: &str, new: &str) -> Tool {
    Tool::from_canonical(
        "Edit",
        json!({"file_path": "a.py", "old_string": old, "new_string": new}),
    )
}

fn assert_raw(patch: &str) {
    match tool_for(patch) {
        Tool::Raw { tool_name, input } => {
            assert_eq!(tool_name, "ApplyPatch");
            assert_eq!(input["patch"], patch, "the raw patch must be kept whole");
        }
        other => panic!("expected a raw ApplyPatch, got {other:?}"),
    }
}

#[test]
fn codex_blank_line_inside_a_hunk_is_context() {
    let patch =
        "*** Begin Patch\n*** Update File: a.py\n@@\n import os\n\n-x = 1\n+x = 2\n*** End Patch";
    assert_eq!(
        tool_for(patch),
        edit("import os\n\nx = 1", "import os\n\nx = 2")
    );
}

#[test]
fn codex_change_before_the_first_hunk_header_is_not_dropped() {
    assert_raw(
        "*** Begin Patch\n*** Update File: a.py\n-x = 1\n+x = 2\n@@\n-y = 1\n+y = 2\n*** End Patch",
    );
}

#[test]
fn codex_single_change_without_a_hunk_header_is_an_edit() {
    let patch = "*** Begin Patch\n*** Update File: a.py\n-x = 1\n+x = 2\n*** End Patch";
    assert_eq!(tool_for(patch), edit("x = 1", "x = 2"));
}

#[test]
fn codex_blank_lines_after_end_of_file_add_nothing() {
    let patch = "*** Begin Patch\n*** Update File: a.py\n@@\n-x = 1\n+x = 2\n*** End of File\n\n\n*** End Patch";
    assert_eq!(tool_for(patch), edit("x = 1", "x = 2"));
}

#[test]
fn codex_other_patch_shapes_are_unchanged() {
    let patch = "*** Begin Patch\n*** Update File: a.py\n@@ def f():\n a\n-b\n+c\n*** End Patch";
    assert_eq!(tool_for(patch), edit("a\nb", "a\nc"));
    let patch = "*** Begin Patch\n*** Add File: a.py\n+one\n+two\n*** End Patch";
    assert_eq!(
        tool_for(patch),
        Tool::from_canonical("Write", json!({"file_path": "a.py", "content": "one\ntwo"})),
    );
    assert_raw("*** Begin Patch\n*** Update File: a.py\n@@\n-x\n+y\n@@\n-z\n+w\n*** End Patch");
    assert_raw("*** Begin Patch\n*** Delete File: a.py\n*** End Patch");
    assert_raw(
        "*** Begin Patch\n*** Update File: a.py\n*** Move to: b.py\n@@\n-x\n+y\n*** End Patch",
    );
}
