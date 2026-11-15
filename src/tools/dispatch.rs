//! Chat-with-tools orchestration.
//!
//! The LLM signals a tool call by emitting a structured marker line in
//! its response:
//!
//! ```text
//! [[TOOL name="<name>" args="<args>"]]
//! ```
//!
//! `chat_with_tools` parses that marker, runs the tool, feeds the
//! result back as a synthetic user turn, and re-asks the LLM for a
//! final natural-language answer. Up to `max_rounds` (1 by default).
//!
//! ## Failure policy
//!
//! A tool failure (unknown name, invalid args, execution error,
//! timeout) MUST NOT break the chat — we degrade gracefully:
//!
//! - Unknown tool name → log warn, return the response with the marker
//!   stripped.
//! - Tool returns `Err` → log warn, return response with a short note
//!   that the tool failed.
//! - Tool times out → log warn, return response noting the timeout.
//! - `max_rounds` exhausted → return the last response with the
//!   marker stripped.
//!
//! In all degraded cases the user still gets something back. The
//! alternative (bubble errors up and crash the chat) is far worse UX.

use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use regex::Regex;

use crate::llm::{LlmEngine, LlmError};
use crate::state::{ChatMessage, MessageRole};

use super::{ToolRegistry, functiongemma::FunctionGemmaRouter, intents};
use crate::tts::sentences::SentenceSplitter;

/// A parsed tool call, lifted out of an LLM response.
#[derive(Debug, PartialEq, Eq)]
pub struct ToolCall {
    pub name: String,
    pub args: String,
}

/// Per-tool execution timeout. Outside this window, we degrade the
/// chat and move on.
const TOOL_TIMEOUT: Duration = Duration::from_secs(5);

/// Cap the args length we'll accept. Anything bigger is almost
/// certainly garbled output from a confused small model.
const MAX_ARGS_LEN: usize = 4096;

/// Cap the response length we'll scan for markers. Genuine BMO
/// responses are 1-3 sentences; if the LLM produces a wall of text
/// it's probably confused and scanning for a tool call would be wasted
/// work.
const MAX_RESPONSE_SCAN: usize = 8192;

/// Take at most `max_chars` CHARACTERS (not bytes) from the start of
/// `s` and return as an owned String. Used in `tracing::info!` lines
/// that want to preview a tool's result or the LLM's reply without
/// panicking on a UTF-8 byte boundary.
///
/// Indexing `&s[..n]` where `n` falls inside a multi-byte UTF-8
/// sequence is a panic (`assertion failed: end of string at ... is
/// not a char boundary`). Spanish narration is full of `á`, `é`,
/// `í`, `ó`, `ú`, `ñ` — two bytes each — so any preview cut at a
/// fixed byte count is one or two characters away from a panic. By
/// walking `char_indices` and counting characters we always stop on
/// a real boundary.
fn preview_chars(s: &str, max_chars: usize) -> String {
    if max_chars == 0 {
        return String::new();
    }
    let mut out = String::with_capacity(s.len().min(max_chars * 4));
    let mut count = 0;
    for ch in s.chars() {
        if count == max_chars {
            break;
        }
        out.push(ch);
        count += 1;
    }
    out
}

/// Strip a leading/trailing markdown code fence wrapping a tool-call
/// payload. Hailo's runtime occasionally wraps its structured output
/// in ` ```json ... ``` ` even when the body is a JSON tool call
/// (observed in production with `Qwen2-1.5B-Instruct-Function-Calling-v1`
/// HEF on 2026-07-09 — the model emits ~250 bytes inside a fence
/// instead of a bare `{"name": "...", ...}`). Without this, the bare
/// JSON extractor would see `` ```json `` as the leading byte and
/// reject the response, falling back to passthrough (so the user
/// reads raw LLM output).
///
/// Recognises:
/// - ` ```json ... ``` ` (language hint `json`)
/// - ` ```JSON ... ``` ` (uppercase)
/// - ` ``` ... ``` ` (no language hint)
/// - Plain text (returns it untouched — zero-cost fast path)
///
/// Important: only strips a fence if the inner content starts with
/// `{` or `[` AND the closing fence is present. We never modify a
/// response that doesn't actually look like a fenced payload, so
/// chitchat replies ("¡Hola! ¿En qué te ayudo?") and messages that
/// mention code mid-sentence pass through unchanged.
fn strip_markdown_fence(text: &str) -> &str {
    let trimmed = text.trim_start_matches('\n').trim_start();
    // Cheap pre-check before going through allocation paths.
    if !trimmed.starts_with("```") {
        return text;
    }
    // Look for opening fence of any of: "```json", "```JSON", "```".
    // We require an optional language hint and a newline before the
    // body, otherwise we risk stripping in-line triple backticks
    // inside a sentence.
    let (after_open, _lang) = if let Some(rest) = trimmed.strip_prefix("```json\n") {
        (rest, Some("json"))
    } else if let Some(rest) = trimmed.strip_prefix("```JSON\n") {
        (rest, Some("JSON"))
    } else if let Some(rest) = trimmed.strip_prefix("```\n") {
        (rest, None)
    } else {
        // The opening fence exists but it's not in the canonical
        // shape we want to swallow — leave the response alone rather
        // than guess at where the body starts.
        return text;
    };
    // Body must be JSON-looking for us to bother; this avoids
    // accidentally swallowing messages like "```rust\nfn main(){}\n```"
    // (Rust is not JSON and we don't want to paper over it).
    let body = after_open.trim_start_matches('\n');
    if !(body.starts_with('{') || body.starts_with('[')) {
        return text;
    }
    // Find closing fence on its own line.
    if let Some(idx) = body.find("\n```") {
        // Trim the body up to (but not including) the closing fence.
        return body[..idx].trim_end();
    }
    text
}

/// Lazily-compiled regex for the tool-call marker.
///
/// Format we accept: `[[TOOL name="<name>" args="<args>"]]`
/// - `(?s)` lets `.` match newlines so multi-line args survive.
/// - Non-greedy `.*?` for the args so the first valid marker wins.
fn tool_marker_regex() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r#"(?s)\[\[TOOL\s+name="(?P<name>[^"]+)"\s+args="(?P<args>.*?)"[\]\)]+"#)
            .expect("hard-coded regex must compile")
    })
}

/// Lazily-compiled regex for the Hailo-style XML tool-call marker.
///
/// Format we accept: `<<<<<<<<<<name>>>>>>>>>` or
/// `<<<<<<<<<<{"name": "...", "arguments": {...}}>>>>>>>>>` (both
/// shapes appear in the wild; older Qwen2-1.5B-Instruct-Function-Calling-v1
/// trained on the bare-name variant, the more recent one expects
/// full JSON).
///
/// The marker is non-greedy and starts at the first `<<<tool_call`
/// (we only support that exact token; `apply_fn_call` and friends
/// from newer formats are deliberately rejected — Hailo FC-v1 v5.3.0
/// uses `tool_call` exclusively).
///
/// `(?s)` lets the body span newlines so the JSON args can be
/// pretty-printed across multiple lines if the model feels like it.
fn xml_tool_call_regex() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"(?s)<<<<<<<<<<(?P<body>[^>]*?)>>>>>>>>>>")
            .expect("hard-coded regex must compile")
    })
}

/// Extract the tool call from a Hailo-style XML `<<<<<<<<<<...>>>>>>>>>>`
/// marker. The body can be either:
///
/// * a bare tool name (e.g. `<<<<<<<<<<get_time>>>>>>>>>>`), or
/// * a JSON object (e.g. `<<<<<<<<<<{"name": "get_time", "arguments": {}}>>>>>>>>>>`).
///
/// Returns the `ToolCall` and the `cleaned_text` with the marker
/// stripped. JSON parse failures fall through to the bare-name
/// interpretation so a malformed JSON yields an empty-args call
/// instead of silently dropping the call.
fn try_extract_xml(text: &str) -> Option<(ToolCall, String)> {
    // Strip markdown fences before matching. The FC-v1 HEF can wrap
    // its `<<...>>` marker in a JSON code fence when run with
    // structured prompts — observed 2026-07-09.
    let text = strip_markdown_fence(text);
    let cap = xml_tool_call_regex().captures(text)?;
    let body = cap.name("body")?.as_str().trim();
    if body.is_empty() {
        return None;
    }
    let m = cap.get(0)?;
    // Try JSON first — Hailo FC-v1 and Function-Calling-v1 both emit
    // an object literal. If that fails, fall back to a bare name.
    if body.starts_with('{') {
        if let Some((name, args)) = parse_xml_body_json(body) {
            if !name.is_empty() && args.len() <= MAX_ARGS_LEN {
                let mut cleaned = String::with_capacity(text.len() - m.len());
                cleaned.push_str(&text[..m.start()]);
                cleaned.push_str(&text[m.end()..]);
                return Some((ToolCall { name, args }, cleaned));
            }
        }
        // Body looked like JSON but failed to parse cleanly. Don't
        // silently fall back to a bare-name match — the model likely
        // emitted broken tool-call garbage and we'd rather surface it
        // to the user_facing_summary path (or the LLM synthesis
        // fallback) than invent a name.
        return None;
    }
    // Bare-name match: only when the body is a clean identifier
    // (lowercase / underscore / digits, short).
    if body.len() <= 64 && re_is_identifier(body) {
        let mut cleaned = String::with_capacity(text.len() - m.len());
        cleaned.push_str(&text[..m.start()]);
        cleaned.push_str(&text[m.end()..]);
        return Some((
            ToolCall {
                name: body.to_string(),
                args: String::new(),
            },
            cleaned,
        ));
    }
    None
}

/// Parse a JSON body of `{"name": "...", "arguments": ...}` into a
/// `(name, args_json)` pair. `arguments` may be a JSON object or any
/// scalar — we re-serialize it as a compact JSON string so the rest of
/// the dispatcher can stay agnostic.
///
/// Returns `None` for syntactically invalid JSON or when the
/// `name` field is missing/empty.
fn parse_xml_body_json(body: &str) -> Option<(String, String)> {
    let value: serde_json::Value = serde_json::from_str(body).ok()?;
    let name = value.get("name")?.as_str()?.to_string();
    if name.is_empty() {
        return None;
    }
    let args_val = value
        .get("arguments")
        .cloned()
        .unwrap_or(serde_json::Value::Null);
    let args = if args_val.is_null() {
        String::new()
    } else {
        serde_json::to_string(&args_val).ok()?
    };
    Some((name, args))
}

fn re_is_identifier(s: &str) -> bool {
    !s.is_empty()
        && s.chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
        && s.chars()
            .next()
            .map_or(false, |c| c.is_ascii_lowercase() || c == '_')
}

/// Fallback for short responses that are JUST `[name]` or
/// `[[name]]`, with optional whitespace inside the brackets.
/// Observed in production: Qwen 1.5B occasionally emits a bare
/// bracketed tool name when it tries to call a tool but misses
/// the full marker format. We accept that as a call with empty
/// arguments — strictly only when the WHOLE trimmed response
/// matches the shape; mixed text like "hola [get_time] amigo"
/// is left alone.
/// Bare-JSON detector for the Hailo FC-v1 structured path.
///
/// When the shim sends `msg_type=1` (structured JSON prompts with
/// tool definitions), Hailo's Qwen2-1.5B-Function-Calling-v1 HEF
/// emits a raw JSON object with no surrounding XML markers:
///   `{"name": "get_time", "arguments": {}}`
/// Hailo's runtime applies the model template internally, so the
/// model "just speaks" its tool-call grammar. We catch this case
/// by trimming the response and requiring it to parse as a single
/// JSON object that has a string `name` field. Anything more
/// complex (prose that mentions JSON, multiple JSON objects, etc.)
/// is left alone and falls through to the existing fallback chain.
fn try_extract_bare_json(text: &str) -> Option<(ToolCall, String)> {
    // Strip markdown-fenced JSON wrappers first (see
    // `strip_markdown_fence`). The FC-v1 HEF has been observed to
    // wrap its tool-call output in ` ```json ... ``` ` from
    // structured prompts starting 2026-07-09.
    let text = strip_markdown_fence(text);
    // Strip Qwen / Hailo end-of-turn markers that trail the JSON
    // body (the model emits the tool call and then `<|im_end|>`).
    // The marker shows up when BMO sends structured messages with
    // tools_json and Hailo's runtime applies the Qwen template.
    let stripped = text.replace("<|im_end|>", "").replace("<|endoftext|>", "");
    let trimmed = stripped.trim();
    if !trimmed.starts_with('{') {
        return None;
    }
    // Find the matching closing brace so trailing junk (commas,
    // stray tokens, whitespace) doesn't break the parse.
    let close_idx = find_matching_close(trimmed)?;
    let json_sub = &trimmed[..close_idx];
    let value: serde_json::Value = match serde_json::from_str(json_sub) {
        Ok(v) => v,
        Err(_) => return None,
    };
    let obj = value.as_object()?;
    let name = obj.get("name").and_then(|v| v.as_str())?;
    if name.is_empty() {
        return None;
    }
    let args_val = obj
        .get("arguments")
        .cloned()
        .unwrap_or(serde_json::Value::Null);
    let args = if args_val.is_null() || args_val.as_object().map_or(false, |o| o.is_empty()) {
        String::new()
    } else {
        serde_json::to_string(&args_val).ok()?
    };
    Some((
        ToolCall {
            name: name.to_string(),
            args,
        },
        String::new(),
    ))
}

/// Walk a string starting at index 0 (the opening `{` has already
/// been verified by the caller) and return the byte index just past
/// the matching closing `}`. Handles nested braces and strings
/// (escaped quotes only — Hailo FC-v1 emits compact JSON without
/// embedded newlines in tool calls in our observed workload).
fn find_matching_close(s: &str) -> Option<usize> {
    if !s.starts_with('{') {
        return None;
    }
    let mut depth: usize = 0;
    let mut in_string = false;
    let mut escape = false;
    for (idx, ch) in s.char_indices() {
        if escape {
            escape = false;
            continue;
        }
        if ch == '\\' && in_string {
            escape = true;
            continue;
        }
        if ch == '"' {
            in_string = !in_string;
            continue;
        }
        if in_string {
            continue;
        }
        if ch == '{' {
            depth += 1;
        } else if ch == '}' {
            depth -= 1;
            if depth == 0 {
                return Some(idx + ch.len_utf8());
            }
        }
    }
    None
}

fn bare_name_regex() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r#"^\[+\s*(?P<name>[a-z_][a-z0-9_]*)\s*\]+$"#)
            .expect("hard-coded regex must compile")
    })
}

/// Find the first `[[TOOL name="..." args="..."]]` marker in `text`.
///
/// Returns:
/// - `Some((ToolCall, cleaned_text))` when a marker was found.
///   `cleaned_text` is `text` with the marker stripped (handy so the
///   final response doesn't expose the marker grammar to the user).
/// - `None` when there's no marker, or the marker is suspiciously
///   long, or the response is too long to scan.
pub fn extract_tool_call(text: &str) -> Option<(ToolCall, String)> {
    if text.len() > MAX_RESPONSE_SCAN {
        return None;
    }

    // 1. Primary (Hailo / Function-Calling models): exact
    //    `<<<<<<<<<<name>>>>>>>>>>` or `<<<<<<<<<<{json}>>>>>>>>>>` format.
    //
    //    Hailo's official system prompt for Qwen2-1.5B-Instruct-Function-Calling-v1
    //    trains the model to emit the XML form, and BMO has been
    //    running on top of it via the `hailo` path since 2026-07.
    //    Trying this first keeps the dispatcher source-compatible
    //    with both engines (no global state, no env reads in the
    //    hot path).
    if let Some(call) = try_extract_xml(text) {
        return Some(call);
    }

    // 2. Bare JSON (Hailo FC-v1 in structured mode): raw
    //    `{"name": "...", "arguments": {...}}` without XML markers.
    if let Some(call) = try_extract_bare_json(text) {
        return Some(call);
    }

    // 3. Legacy (CPU Qwen 2.5-3B): exact
    //    `[[TOOL name="X" args="Y"]]` format.
    if let Some(call) = try_extract_primary(text) {
        return Some(call);
    }

    // 3. Hailo fallback for short responses that are JUST
    //    bare-name style. We don't try to guess the body — the
    //    bare-name style is already covered by `try_extract_xml`.
    let trimmed = text.trim();
    if !trimmed.is_empty() && trimmed.len() <= 64 {
        if let Some(cap) = bare_name_regex().captures(trimmed) {
            if let Some(name) = cap.name("name") {
                return Some((
                    ToolCall {
                        name: name.as_str().to_string(),
                        args: String::new(),
                    },
                    String::new(),
                ));
            }
        }
    }

    None
}

fn try_extract_primary(text: &str) -> Option<(ToolCall, String)> {
    let cap = tool_marker_regex().captures(text)?;
    let name = cap.name("name")?.as_str();
    let args = cap.name("args")?.as_str();
    if name.is_empty() || args.len() > MAX_ARGS_LEN {
        return None;
    }
    let m = cap.get(0)?;
    let mut cleaned = String::with_capacity(text.len() - m.len());
    cleaned.push_str(&text[..m.start()]);
    cleaned.push_str(&text[m.end()..]);
    Some((
        ToolCall {
            name: name.to_string(),
            args: args.to_string(),
        },
        cleaned,
    ))
}

/// Reply used when the LLM only produced a call to a tool that does not
/// exist, so the user never sees raw tool-call JSON.
const UNKNOWN_TOOL_REPLY: &str = "Uy, eso todavía no sé hacerlo. ¿Me lo pides de otra forma?";

/// Whether `text` is a (possibly truncated) JSON tool call rather than
/// prose: it starts with `{` or `[`, optionally inside a code fence, and
/// mentions a `"name"` or `"arguments"` key.
fn looks_like_tool_call_json(text: &str) -> bool {
    let body = text
        .trim()
        .trim_start_matches("```json")
        .trim_start_matches("```")
        .trim_start();
    (body.starts_with('{') || body.starts_with('['))
        && (body.contains("\"name\"") || body.contains("\"arguments\""))
}

/// Chat with the LLM, transparently executing any tools the LLM asks
/// for. Currently does at most one tool round-trip per turn — the
/// infrastructure supports more (`max_rounds`), but for Qwen 1.5B
/// chaining produced garbled responses in pre-flight testing.
///
/// `engine` is wrapped behind a `Mutex` for serialization across
/// Telegram messages. The lock is released before each async tool
/// execution so tool I/O doesn't stall the bot's other tasks.
///
/// `history` is the conversation so far; this function does NOT
/// persist any of the tool-execution messages back into it — that's
/// the caller's responsibility once they have the final answer.
pub async fn chat_with_tools(
    engine: Arc<Mutex<dyn LlmEngine>>,
    registry: Arc<ToolRegistry>,
    base_system_prompt: &str,
    user_message: &str,
    history: &[ChatMessage],
) -> Result<String, LlmError> {
    if let Some(reply) = deterministic_reply(&registry, user_message).await {
        return Ok(reply);
    }
    chat_with_tools_inner(
        engine,
        registry,
        base_system_prompt,
        user_message,
        history.to_vec(),
        1, // max_rounds
    )
    .await
}

/// Like [`chat_with_tools`], but sends the reply to `speech` piece by
/// piece as it is generated, so the caller can start speaking the first
/// sentence while the model writes the rest. Returns the full reply for
/// display.
///
/// Everything sent on `speech`, concatenated, is what should be spoken;
/// the caller must not also speak the returned text. Deterministic
/// replies and replies from the non-streaming path are sent as one piece.
///
/// Streaming is only used when no tool is offered to the model
/// ([`ToolRegistry::model_tool_names`] is empty): the reply is then plain
/// prose and needs no tool-call parsing. A reply that still looks like a
/// tool call is never spoken; [`UNKNOWN_TOOL_REPLY`] is sent instead.
pub async fn chat_with_tools_streaming(
    engine: Arc<Mutex<dyn LlmEngine>>,
    registry: Arc<ToolRegistry>,
    base_system_prompt: &str,
    user_message: &str,
    history: &[ChatMessage],
    speech: tokio::sync::mpsc::UnboundedSender<String>,
) -> Result<String, LlmError> {
    let send = |text: &str| {
        let text = strip_end_markers(text);
        if !text.is_empty() && speech.send(text.to_string()).is_err() {
            tracing::debug!(target: "bmo_ai::tools", "speech receiver dropped");
        }
    };

    if let Some(reply) = deterministic_reply(&registry, user_message).await {
        // Sentence by sentence, so a cached opener ("¡Mecachis!") plays
        // while the rest is synthesized.
        for sentence in crate::tts::sentences::split_all(&reply) {
            send(&sentence);
        }
        return Ok(reply);
    }
    if !registry.model_tool_names().is_empty() {
        let reply = chat_with_tools_inner(
            engine,
            registry,
            base_system_prompt,
            user_message,
            history.to_vec(),
            1,
        )
        .await?;
        send(&reply);
        return Ok(reply);
    }

    let system_prompt = format!("{}{}", base_system_prompt, registry.prompt_block());
    let tools = registry.tools_hailo_json();
    let past = history.to_vec();
    let message = user_message.to_string();
    let sentence_tx = speech.clone();
    let started = std::time::Instant::now();
    let (raw, spoke) = tokio::task::spawn_blocking(move || {
        let mut eng = engine
            .lock()
            .map_err(|_| LlmError::InferenceFailed("LLM mutex poisoned".into()))?;
        let mut splitter = SentenceSplitter::new();
        let mut first_sentence_logged = false;
        let mut on_chunk = |chunk: &str| {
            for sentence in splitter.push(chunk) {
                if !first_sentence_logged {
                    first_sentence_logged = true;
                    tracing::info!(
                        target: "bmo_ai::tools",
                        "first sentence ready after {:?}",
                        started.elapsed()
                    );
                }
                if sentence_tx.send(sentence).is_err() {
                    tracing::debug!(target: "bmo_ai::tools", "speech receiver dropped");
                }
            }
        };
        let raw =
            eng.complete_structured_stream(&system_prompt, &past, &message, &tools, &mut on_chunk)?;
        if let Some(rest) = splitter.finish() {
            if sentence_tx.send(rest).is_err() {
                tracing::debug!(target: "bmo_ai::tools", "speech receiver dropped");
            }
        }
        Ok::<_, LlmError>((raw, splitter.emitted()))
    })
    .await
    .map_err(|error| LlmError::InferenceFailed(format!("LLM task failed: {error}")))??;

    tracing::info!(
        target: "bmo_ai::tools",
        "streamed LLM reply in {:?} (len={}): {:?}",
        started.elapsed(),
        raw.chars().count(),
        preview_chars(&raw, 200),
    );

    let text = strip_end_markers(&raw);
    if looks_like_tool_call_json(text) || extract_tool_call(text).is_some() {
        // No tool is offered, so this is an invented call (Hailo FC-v1
        // does that): never show or speak it.
        tracing::warn!(
            target: "bmo_ai::tools",
            "streamed reply looks like a tool call; replying with fallback"
        );
        if !spoke {
            send(UNKNOWN_TOOL_REPLY);
        }
        return Ok(UNKNOWN_TOOL_REPLY.to_string());
    }
    if !spoke {
        // Held back (e.g. it started with markup) but turned out to be prose.
        send(text);
    }
    Ok(text.to_string())
}

/// Cut a reply at the first chat-template end marker and trim it.
fn strip_end_markers(text: &str) -> &str {
    let end = ["<|im_end|>", "<|endoftext|>", "<|im_start|>"]
        .iter()
        .filter_map(|m| text.find(m))
        .min()
        .unwrap_or(text.len());
    text[..end].trim()
}

/// Answer `user_message` without any model when it is a routine's
/// trigger phrase, a bare greeting, or a command that
/// [`commands::resolve`](super::commands::resolve) turns into tool calls
/// (possibly several, chained with "y"), or rejects.
///
/// This skips the router and the LLM entirely (they cost ~6 s and
/// ~8–15 s on the Pi). Returns `None`, so the caller falls back to the
/// model path, when nothing matches or the tool fails.
///
/// [`Tool::match_intent`]: super::Tool::match_intent
/// [`Tool::user_facing_summary`]: super::Tool::user_facing_summary
async fn deterministic_reply(registry: &ToolRegistry, user_message: &str) -> Option<String> {
    let seed = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let ctx = registry.command_context().await;
    // A routine's trigger phrase wins over the greeting ("buenas noches"
    // may be both).
    let trigger = super::commands::resolve_trigger(registry, &ctx, user_message);
    if trigger.is_none() {
        if let Some(reply) = intents::greeting_reply(user_message, seed) {
            tracing::info!(target: "bmo_ai::tools", "greeting answered deterministically");
            return Some(reply.to_string());
        }
    }

    let started = std::time::Instant::now();
    let resolution = match trigger {
        Some(resolution) => resolution,
        None => super::commands::resolve(registry, &ctx, user_message),
    };
    match resolution {
        super::commands::Resolution::NotACommand => None,
        super::commands::Resolution::Rejected(reply) => {
            tracing::info!(target: "bmo_ai::tools", "command rejected: {:?}", preview_chars(&reply, 120));
            Some(reply)
        }
        super::commands::Resolution::Plan(plan) => {
            tracing::info!(target: "bmo_ai::tools", ?plan, "command plan");
            let reply = super::commands::run(&plan).await;
            tracing::info!(
                target: "bmo_ai::tools",
                "command answered deterministically in {:?}: {:?}",
                started.elapsed(),
                preview_chars(&reply, 120),
            );
            Some(reply)
        }
    }
}

/// Inner loop, iterative. We use a loop instead of recursion so the
/// resulting future has a fixed size (Rust rejects `async fn` that
/// recurses on itself — E0733 — because the future's size would be
/// unbounded).
///
/// Each iteration:
///   1. Build prompt + call engine.
///   2. Look for a tool marker in the response.
///   3. If no marker → done, return raw response.
///   4. If marker but no rounds left → degrade, return cleaned.
///   5. If marker + rounds left → execute tool, append to history,
///      set up next iteration with a synthesis follow-up prompt.
async fn chat_with_tools_inner(
    engine: Arc<Mutex<dyn LlmEngine>>,
    registry: Arc<ToolRegistry>,
    base_system_prompt: &str,
    user_message: &str,
    mut history: Vec<ChatMessage>,
    mut rounds_left: usize,
) -> Result<String, LlmError> {
    let mut current_user_message: String = user_message.to_string();
    let mut router_attempted = false;

    // The structured entry point takes the tools list as an argument
    // each round, so we don't need a separate `set_tools_json` call
    // here. Kept the trait method in place for engines that prefer
    // eager setup.
    loop {
        let system_prompt = format!("{}{}", base_system_prompt, registry.prompt_block());

        // FunctionGemma is an opt-in, lightweight first-pass router.
        // It runs only for the initial user request: later iterations
        // synthesize a response after a tool result and must use BMO's
        // conversational engine instead.
        let routed_call = if router_attempted {
            None
        } else {
            router_attempted = true;
            // The router shells out to llama-cli and blocks; keep it off the
            // async workers so state updates (the web face) are not starved.
            let routed = match FunctionGemmaRouter::from_env() {
                Some(router) => {
                    let registry = registry.clone();
                    let message = current_user_message.clone();
                    match tokio::task::spawn_blocking(move || router.route(&registry, &message))
                        .await
                    {
                        Ok(result) => Some(result),
                        Err(error) => {
                            tracing::warn!(
                                target: "bmo_ai::tools",
                                %error,
                                "FunctionGemma routing task failed; falling back to LLM"
                            );
                            None
                        }
                    }
                }
                None => None,
            };
            match routed {
                Some(result) => match result {
                    Ok(Some(call)) => {
                        tracing::info!(
                            target: "bmo_ai::tools",
                            tool = %call.name,
                            "FunctionGemma selected a tool"
                        );
                        Some((
                            ToolCall {
                                name: call.name,
                                args: call.args,
                            },
                            String::new(),
                        ))
                    }
                    Ok(None) => {
                        tracing::info!(
                            target: "bmo_ai::tools",
                            "FunctionGemma selected no tool; falling back to conversational LLM"
                        );
                        None
                    }
                    Err(error) => {
                        // The optional router must never make chat unavailable.
                        // Missing model/binary and malformed local setup fall back
                        // to the already-proven conversational path.
                        tracing::warn!(
                            target: "bmo_ai::tools",
                            %error,
                            "FunctionGemma routing unavailable; falling back to LLM"
                        );
                        None
                    }
                },
                None => None,
            }
        };

        let raw_response = if routed_call.is_none() {
            // Use the structured entry point. The Hailo engine
            // forwards role/content dicts + tools_json to its
            // runtime; the CPU engine falls back to building ChatML
            // and reusing the legacy complete() path (per the trait
            // default).
            //
            // Inference blocks for seconds (subprocess I/O behind a
            // std Mutex), so it runs on the blocking pool. Running it
            // inline stalled other tasks on the same worker, e.g. the
            // web face only received "Thinking" after the reply.
            let tools = registry.tools_hailo_json();
            let engine = engine.clone();
            let prompt = system_prompt.clone();
            let past = history.clone();
            let message = current_user_message.clone();
            tokio::task::spawn_blocking(move || {
                let mut eng = engine
                    .lock()
                    .map_err(|_| LlmError::InferenceFailed("LLM mutex poisoned".into()))?;
                eng.complete_structured(&prompt, &past, &message, &tools)
            })
            .await
            .map_err(|error| LlmError::InferenceFailed(format!("LLM task failed: {error}")))??
        } else {
            String::new()
        };

        let Some((call, cleaned)) = routed_call.or_else(|| extract_tool_call(&raw_response)) else {
            // At info level (not debug) so we see the raw LLM output
            // in production logs. With Qwen 3B still inconsistent
            // about emitting markers, visibility is more valuable than
            // log quietness — every chat produces one of these when the
            // model doesn't follow the directive.
            tracing::info!(
                target: "bmo_ai::tools",
                "no tool marker matched, LLM said (len={}): {:?}",
                raw_response.chars().count(),
                preview_chars(&raw_response, 200),
            );
            if looks_like_tool_call_json(&raw_response) {
                // A call we could not parse (often cut off by the token
                // limit). It is not prose, so don't show or speak it.
                tracing::warn!(
                    target: "bmo_ai::tools",
                    "LLM returned unparseable tool-call JSON; replying with fallback"
                );
                return Ok(UNKNOWN_TOOL_REPLY.to_string());
            }
            return Ok(raw_response);
        };

        // Out of rounds. Return cleaned so the user doesn't see a
        // stranded marker in their chat.
        if rounds_left == 0 {
            let trimmed = cleaned.trim();
            return Ok(if trimmed.is_empty() {
                raw_response
            } else {
                trimmed.to_string()
            });
        }

        // Unknown tool → degrade gracefully. (We log here but return
        // the cleaned text so the user gets a sensible chat output.)
        let Some(tool) = registry.get(&call.name) else {
            tracing::warn!(
                target: "bmo_ai::tools",
                "LLM emitted marker for unknown tool '{}'; returning cleaned response",
                call.name
            );
            // With nothing else around the call, the raw response is just
            // the call itself (often JSON from Hailo FC-v1 inventing a
            // function). Never show or speak that to the user.
            let trimmed = cleaned.trim();
            return Ok(if trimmed.is_empty() {
                UNKNOWN_TOOL_REPLY.to_string()
            } else {
                trimmed.to_string()
            });
        };

        // Execute with a timeout. Failures degrade the chat rather
        // than propagate as errors.
        let execution_start = std::time::Instant::now();
        let execution = tokio::time::timeout(TOOL_TIMEOUT, tool.execute(&call.args)).await;
        let tool_result = match execution {
            Ok(Ok(r)) => {
                tracing::info!(
                    target: "bmo_ai::tools",
                    "Tool '{}' executed in {:?}, result {} chars: {:?}",
                    call.name,
                    execution_start.elapsed(),
                    r.chars().count(),
                    preview_chars(&r, 120),
                );
                r
            }
            Ok(Err(e)) => {
                tracing::warn!(
                    target: "bmo_ai::tools",
                    "Tool '{}' failed: {e}",
                    call.name
                );
                return Ok(format!(
                    "{}\n\n[Error al ejecutar {}: {}]",
                    cleaned.trim(),
                    call.name,
                    e
                ));
            }
            Err(_) => {
                tracing::warn!(
                    target: "bmo_ai::tools",
                    "Tool '{}' timed out after {:?}",
                    call.name,
                    TOOL_TIMEOUT
                );
                return Ok(format!(
                    "{}\n\n[La herramienta {} excedió el tiempo de espera]",
                    cleaned.trim(),
                    call.name
                ));
            }
        };

        // Short-circuit when the tool already produced a user-ready
        // reply. Skipping the LLM synthesis removes the most common
        // Qwen 3B failure mode (it would otherwise paraphrase the
        // tool result with made-up numbers — "once menos veinte" when
        // the actual hh:mm is 23:38). No marker ever reaches the
        // user, no extra round is wasted.
        //
        // The tool gets both `user_message` (so it can decide which
        // sub-fields to surface — see `get_time`'s scope detector)
        // and the raw `tool_result` payload.
        if let Some(reply) = tool.user_facing_summary(&current_user_message, &tool_result) {
            tracing::info!(
                target: "bmo_ai::tools",
                "Tool '{}' returned user_facing_summary ({} chars): {:?}",
                call.name,
                reply.len(),
                &reply[..reply.len().min(120)]
            );
            return Ok(reply);
        }

        // Append the cleaned assistant turn and the tool result to
        // history. Future iterations of the loop see them.
        history.push(ChatMessage {
            role: MessageRole::Assistant,
            content: cleaned.clone(),
        });
        // Tool response format depends on the engine. Hailo's
        // FC-v1 training expects `<tool_response>...</tool_response>`
        // markers; the original CPU Qwen 3B path stays with the
        // bracket-prefixed form so existing tests don't churn. Read
        // the env at runtime — env reads are cheap and this
        // function is already CPU-bound.
        let is_hailo = std::env::var("LLM_ENGINE")
            .map(|v| v == "hailo")
            .unwrap_or(false);
        let tool_response_str = if is_hailo {
            format!("<tool_response>\n{}\n</tool_response>", tool_result)
        } else {
            format!(
                "[Resultado de la herramienta {} con args={:?}]\n{}",
                call.name, call.args, tool_result
            )
        };
        history.push(ChatMessage {
            role: MessageRole::User,
            content: tool_response_str,
        });
        rounds_left -= 1;

        // Set up the next round: the LLM already saw the user's
        // original question and emitted its tool-call intent; we now
        // ask it to synthesize a natural-language answer that
        // integrates the tool result.
        current_user_message = "Integra el resultado de la herramienta en tu respuesta al usuario, en español y con tu personalidad.".to_string();
    }
}

/// Suppress unused warning when no longer needed.
const _: () = ();

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tools::{Tool, ToolError};
    use std::sync::Arc;
    use tokio::sync::Mutex as AsyncMutex;

    #[test]
    fn strip_markdown_fence_unwraps_json_fence() {
        // The exact payload the owner saw at 2026-07-09T12:57:35Z on the
        // live bot, copied from the production log:
        let raw = "```json\n{\"name\": \"get_time\", \"arguments\": {\"name\": \"current\"}}\n```";
        let stripped = strip_markdown_fence(raw);
        assert_eq!(
            stripped,
            "{\"name\": \"get_time\", \"arguments\": {\"name\": \"current\"}}"
        );
    }

    #[test]
    fn strip_markdown_fence_unwraps_no_language_hint() {
        let raw = "```\n[1, 2, 3]\n```";
        assert_eq!(strip_markdown_fence(raw), "[1, 2, 3]");
    }

    #[test]
    fn strip_markdown_fence_passes_plain_text_through() {
        // Chitchat must NOT be swallowed just because it contains a
        // backtick somewhere.
        let s = "¡Hola! ¿En qué te ayudo?";
        assert_eq!(strip_markdown_fence(s), s);
    }

    #[test]
    fn strip_markdown_fence_ignores_non_json_fences() {
        // A fenced Rust code block must NOT be unwrapped even though
        // it has the same ` ``` ... ``` ` shape — the body doesn't
        // start with `{` or `[`, so we leave it alone.
        let s = "```rust\nfn main() {}\n```";
        assert_eq!(strip_markdown_fence(s), s);
    }

    #[test]
    fn try_extract_bare_json_handles_markdown_fence() {
        // The full path from LLM → dispatcher: this is the exact
        // 250-byte payload the FC-v1 HEF returned in production.
        let raw = "```json\n{\"name\": \"get_time\", \"arguments\": {\"name\": \"current\"}}\n```";
        let (call, _cleaned) = try_extract_bare_json(raw).expect("must extract");
        assert_eq!(call.name, "get_time");
        assert_eq!(call.args, r#"{"name":"current"}"#);
    }

    #[test]
    fn preview_chars_does_not_panic_on_multibyte_strings() {
        // Production regression: the old log lines sliced strings
        // at a fixed byte count, which panicked when byte 120 fell
        // inside a multi-byte UTF-8 character (e.g. "ó"). Spanish
        // narration is full of á/é/í/ó/ú/ñ — every cut was one
        // character away from a panic.
        let s = "las doce y tres de la noche con acentuación: áéíóúñ";
        for max in 0..=s.chars().count() {
            let p = preview_chars(s, max);
            // The result must round-trip: every byte in p is a
            // complete UTF-8 char taken from the head of s.
            assert!(
                s.chars().take(max).collect::<String>() == p,
                "preview_chars({max}) mismatch: got {p:?}"
            );
        }
    }

    #[test]
    fn preview_chars_handles_empty_input() {
        assert_eq!(preview_chars("", 50), "");
        assert_eq!(preview_chars("", 0), "");
    }

    fn registry_with(tool: Arc<dyn Tool>) -> Arc<ToolRegistry> {
        let mut r = ToolRegistry::new();
        r.register(tool);
        Arc::new(r)
    }

    fn echo_tool() -> Arc<dyn Tool> {
        struct Echo;
        #[async_trait::async_trait]
        impl Tool for Echo {
            fn name(&self) -> &'static str {
                "echo"
            }
            fn description(&self) -> &'static str {
                "returns args"
            }
            fn parameter_schema(&self) -> &'static str {
                "string to echo"
            }
            async fn execute(&self, args: &str) -> Result<String, ToolError> {
                Ok(format!("echo:{args}"))
            }
        }
        Arc::new(Echo)
    }

    fn slow_tool() -> Arc<dyn Tool> {
        struct Slow;
        #[async_trait::async_trait]
        impl Tool for Slow {
            fn name(&self) -> &'static str {
                "slow"
            }
            fn description(&self) -> &'static str {
                "sleeps"
            }
            fn parameter_schema(&self) -> &'static str {
                "none"
            }
            async fn execute(&self, _args: &str) -> Result<String, ToolError> {
                tokio::time::sleep(Duration::from_secs(60)).await;
                Ok("done".into())
            }
        }
        Arc::new(Slow)
    }

    fn failing_tool() -> Arc<dyn Tool> {
        struct Fail;
        #[async_trait::async_trait]
        impl Tool for Fail {
            fn name(&self) -> &'static str {
                "fail"
            }
            fn description(&self) -> &'static str {
                "always errors"
            }
            fn parameter_schema(&self) -> &'static str {
                "none"
            }
            async fn execute(&self, _: &str) -> Result<String, ToolError> {
                Err(ToolError {
                    name: "fail".into(),
                    source: anyhow::anyhow!("kaboom"),
                })
            }
        }
        Arc::new(Fail)
    }

    /// Test engine that returns each response at most once, in order.
    /// Empty queue yields an empty string (mimics Noop behaviour for
    /// the "no more rounds" path).
    struct ScriptedEngine {
        responses: AsyncMutex<Vec<String>>,
    }
    impl ScriptedEngine {
        fn new(responses: Vec<String>) -> Self {
            Self {
                responses: AsyncMutex::new(responses),
            }
        }
    }
    impl LlmEngine for ScriptedEngine {
        fn chat(&mut self, _msg: &str, _history: &[ChatMessage]) -> Result<String, LlmError> {
            let mut q = self
                .responses
                .try_lock()
                .map_err(|_| LlmError::InferenceFailed("scripted engine locked".into()))?;
            Ok(q.pop().unwrap_or_default())
        }
    }

    fn engine_with(responses: Vec<String>) -> Arc<Mutex<dyn LlmEngine>> {
        Arc::new(Mutex::new(ScriptedEngine::new(responses)))
    }

    // ── extract_tool_call ──────────────────────────────────────────────

    #[test]
    fn no_marker_returns_none() {
        assert!(extract_tool_call("Hola, cómo estás?").is_none());
    }

    #[test]
    fn parses_simple_marker() {
        let (call, cleaned) =
            extract_tool_call("Voy a buscar.\n[[TOOL name=\"echo\" args=\"hola\"]]\n").unwrap();
        assert_eq!(call.name, "echo");
        assert_eq!(call.args, "hola");
        assert_eq!(cleaned, "Voy a buscar.\n\n");
    }

    #[test]
    fn parses_marker_with_multiline_args() {
        let (call, cleaned) =
            extract_tool_call("[[TOOL name=\"echo\" args=\"línea uno\nlínea dos\"]]trailing")
                .unwrap();
        assert_eq!(call.name, "echo");
        assert_eq!(call.args, "línea uno\nlínea dos");
        assert_eq!(cleaned, "trailing");
    }

    #[test]
    fn parses_marker_without_text_around_it() {
        let (call, cleaned) = extract_tool_call("[[TOOL name=\"x\" args=\"y\"]]").unwrap();
        assert_eq!(call.name, "x");
        assert_eq!(cleaned, "");
    }

    #[test]
    fn parses_marker_with_empty_args() {
        // Real-world case observed: Qwen emits exactly this string and
        // the user sees it verbatim in chat. Make sure the regex
        // catches args="" (the empty-args case).
        let (call, cleaned) =
            extract_tool_call("[[TOOL name=\"get_time\" args=\"\"]]").expect("matched");
        assert_eq!(call.name, "get_time");
        assert_eq!(call.args, "");
        assert_eq!(cleaned, "");
    }

    #[test]
    fn parses_hailo_xml_tool_call_bare_name() {
        let (call, cleaned) = extract_tool_call("<<<<<<<<<<get_time>>>>>>>>>>").expect("matched");
        assert_eq!(call.name, "get_time");
        assert_eq!(call.args, "");
        assert_eq!(cleaned, "");
    }

    #[test]
    fn parses_hailo_xml_tool_call_with_json_args() {
        let (call, cleaned) = extract_tool_call(
            "Voy a consultarlo.\n<<<<<<<<<<{\"name\": \"get_time\", \"arguments\": {\"foo\": \"bar\"}}>>>>>>>>>>\nfin",
        )
        .expect("matched");
        assert_eq!(call.name, "get_time");
        // The arguments object is serialised as a compact JSON string
        // and passed through to the tool unchanged.
        assert_eq!(call.args, "{\"foo\":\"bar\"}");
        assert_eq!(cleaned, "Voy a consultarlo.\n\nfin");
    }

    #[test]
    fn parses_hailo_xml_tool_call_with_empty_arguments_field() {
        let (call, cleaned) =
            extract_tool_call("<<<<<<<<<<{\"name\": \"get_time\", \"arguments\": null}>>>>>>>>>>")
                .expect("matched");
        assert_eq!(call.name, "get_time");
        // `arguments: null` collapses to empty args.
        assert_eq!(call.args, "");
        assert_eq!(cleaned, "");
    }

    #[test]
    fn hailo_xml_takes_priority_over_legacy_marker() {
        // If both formats appear in the same response (rare but
        // possible during the rolling migration), the Hailo XML wins
        // because that's the active engine's expected grammar.
        let text = "<<<<<<<<<<get_time>>>>>>>>>> and also [[TOOL name=\"wont_use\" args=\"x\"]]";
        let (call, _) = extract_tool_call(text).expect("matched");
        assert_eq!(call.name, "get_time");
    }

    #[test]
    fn parses_hailo_structured_bare_json_tool_call() {
        // Hailo FC-v1 in structured (msg_type=1) mode emits bare
        // JSON with no XML markers. This is the most common shape
        // observed from the FC-v1 HEF in production.
        let (call, cleaned) =
            extract_tool_call("{\"name\": \"get_time\", \"arguments\": {}}").expect("matched");
        assert_eq!(call.name, "get_time");
        assert_eq!(call.args, "");
        assert_eq!(cleaned, "");
    }

    #[test]
    fn parses_hailo_structured_bare_json_with_args() {
        let (call, cleaned) =
            extract_tool_call("{\"name\": \"weather\", \"arguments\": {\"city\": \"Madrid\"}}")
                .expect("matched");
        assert_eq!(call.name, "weather");
        assert_eq!(call.args, "{\"city\":\"Madrid\"}");
        assert_eq!(cleaned, "");
    }

    #[test]
    fn ignores_prose_that_happens_to_contain_json() {
        // A paragraph that mentions JSON but is not a single tool
        // call must NOT be detected as one. Otherwise chit-chat
        // would misfire into tool dispatch when the model talks
        // about JSON data structures.
        let text = "Aquí tienes el JSON: {\"name\":\"get_time\"}\nfin";
        assert!(extract_tool_call(text).is_none());
    }

    #[test]
    fn parses_hailo_structured_bare_json_with_trailing_im_end() {
        // Hailo FC-v1 in structured mode emits the tool call as bare
        // JSON followed by the Qwen end-of-turn token. The dispatcher
        // must strip the trailing token before parsing.
        let (call, _cleaned) =
            extract_tool_call("{\"name\": \"get_time\", \"arguments\": {}}<|im_end|>")
                .expect("matched");
        assert_eq!(call.name, "get_time");
        assert_eq!(call.args, "");
    }

    #[test]
    fn parses_hailo_structured_bare_json_with_whitespace() {
        // Multi-line or padded JSON should still parse cleanly.
        let (call, _cleaned) = extract_tool_call(
            "{ \"name\": \"weather\", \"arguments\": {\"city\": \"Madrid\"} }<|im_end|>",
        )
        .expect("matched");
        assert_eq!(call.name, "weather");
        assert_eq!(call.args, "{\"city\":\"Madrid\"}");
    }

    #[test]
    fn parses_real_hailo_fc_v1_output() {
        // Exact shape observed in production smoke-testing the
        // Qwen2-1.5B-Instruct-Function-Calling-v1 HEF through the
        // shim in structured (msg_type=1) mode. The model emits
        // bare JSON with tool-call hallucinated args followed by
        // the Qwen end-of-turn token. The dispatcher must extract
        // the call cleanly.
        let raw = r#"{"name": "get_time", "arguments": {"type": "function", "name": "request"}}<|im_end|>"#;
        let (call, _cleaned) = extract_tool_call(raw).expect("matched");
        assert_eq!(call.name, "get_time");
        assert!(call.args.contains("request"));
    }

    #[test]
    fn hailo_xml_rejects_invalid_json() {
        // Body looks like JSON but malformed — we do NOT fall back to
        // bare-name interpretation because the model was clearly
        // trying to emit structured args; routing that as a bare
        // name would silently mis-route.
        let result = extract_tool_call("<<<<<<<<<<{not valid json>>>>>>>>>>");
        assert!(result.is_none());
    }

    #[test]
    fn tool_with_user_facing_summary_skips_synthesis() {
        // get_time is the canonical example: its payload already
        // contains the Spanish narration the user will hear, so we
        // short-circuit the LLM synthesis step. Without this, Qwen 3B
        // routinely paraphrases the payload with hallucinated numbers
        // (production observed: returned "once menos veinte" at
        // 23:38). Verify the short-circuit returns the direct reply
        // and is observable through `chat_with_tools`.
        use crate::tools::builtin::get_time::GetTime;
        use std::sync::Arc;
        let mut reg = ToolRegistry::new();
        reg.register(Arc::new(GetTime));

        let eng = engine_with(vec!["[[TOOL name=\"get_time\" args=\"\"]]".to_string()]);

        // "qué hora es" with no other keywords → scope = { time }.
        // Reply MUST be only the time narration — no weekday, no
        // day-of-month, no month. This guards against the previous
        // bug where the reply always included the weekday.
        let resp = tokio::runtime::Runtime::new()
            .unwrap()
            .block_on(crate::tools::dispatch::chat_with_tools(
                eng,
                Arc::new(reg),
                "",
                "qué hora es",
                &[],
            ))
            .expect("must succeed");

        assert!(
            !resp.contains("Resultado de la herramienta"),
            "user_facing_summary must skip history append + synthesis; got: {resp:?}"
        );
        assert!(
            !resp.contains("[[TOOL"),
            "no raw marker should leak into the visible response; got: {resp:?}"
        );

        let lowered = resp.to_lowercase();
        // Use the same narration-suffix detector as `get_time`'s
        // own tests — narration for hour 1 is "la una" (singular)
        // which would slip past any "las " / "es med" prefix check.
        // Substring match (not ends_with) because combined replies
        // continue with ", hoy es <weekday>" after the narration.
        assert!(
            lowered.contains("de la mañana")
                || lowered.contains("de la tarde")
                || lowered.contains("de la noche")
                || lowered.contains("del mediodía")
                || lowered.contains("es medianoche")
                || lowered.contains("es mediodía"),
            "expected a Spanish time-narration phrase, got: {resp:?}"
        );
        let weekdays = [
            "lunes",
            "martes",
            "miércoles",
            "jueves",
            "viernes",
            "sábado",
            "domingo",
        ];
        for wd in weekdays {
            assert!(
                !lowered.contains(wd),
                "time-only reply leaked weekday {wd}: {resp:?}"
            );
        }
        assert!(
            !lowered.contains("estamos a ") && !lowered.contains("mes de"),
            "time-only reply leaked day-of-month or month: {resp:?}"
        );
    }

    #[test]
    fn parses_marker_with_close_paren_variant() {
        // Qwen 3B occasionally closes the marker with `)]` instead of `]]`
        // (treats it like a function call and adds a closing paren). The
        // regex must accept both shapes so the dispatch doesn't return
        // the raw marker to the user. Real-world production case.
        let (call, _cleaned) = extract_tool_call("[[TOOL name=\"get_time\" args=\"\")]")
            .expect("matched with close-paren");
        assert_eq!(call.name, "get_time");
        assert_eq!(call.args, "");

        let (call, _) = extract_tool_call("[[TOOL name=\"echo\" args=\"hola\")]").expect("matched");
        assert_eq!(call.name, "echo");
        assert_eq!(call.args, "hola");
    }

    #[test]
    fn parses_marker_with_close_bracket_paren_variant() {
        // Second variant Qwen produced: `])` (close-bracket then
        // close-paren) instead of `)]`. Same root cause — model
        // thinks the marker is a function call. The regex accepts any
        // mix of `]` and `)` at the end.
        let (call, _) = extract_tool_call("[[TOOL name=\"get_time\" args=\"\"])")
            .expect("matched with ]) variant");
        assert_eq!(call.name, "get_time");
        assert_eq!(call.args, "");

        // Multiple brackets / parens should also work.
        let (call, _) = extract_tool_call("[[TOOL name=\"echo\" args=\"x\"]])]").expect("matched");
        assert_eq!(call.name, "echo");
        assert_eq!(call.args, "x");
    }

    #[test]
    fn rejects_garbage_with_oversized_args() {
        let big = "a".repeat(MAX_ARGS_LEN + 1);
        let text = format!("[[TOOL name=\"echo\" args=\"{}\"]]", big);
        assert!(extract_tool_call(&text).is_none());
    }

    #[test]
    fn first_marker_wins_when_multiple_present() {
        // Non-greedy match should pick the first one.
        let (call, _cleaned) = extract_tool_call(
            "[[TOOL name=\"first\" args=\"1\"]] mid [[TOOL name=\"second\" args=\"2\"]]",
        )
        .unwrap();
        assert_eq!(call.name, "first");
        assert_eq!(call.args, "1");
    }

    // ── chat_with_tools (integration) ──────────────────────────────────

    #[test]
    fn fallback_recognizes_bare_bracketed_name() {
        // Qwen 1.5B occasionally emits just `[get_time]` trying to
        // invoke a tool but missing the full marker format. We
        // accept that as a tool call with empty args.
        let (call, cleaned) = extract_tool_call("[[get_time]]").expect("matched");
        assert_eq!(call.name, "get_time");
        assert_eq!(call.args, "");
        assert_eq!(cleaned, "");

        let (call, cleaned) = extract_tool_call("[get_time]").expect("matched");
        assert_eq!(call.name, "get_time");
        assert_eq!(cleaned, "");

        let (call, _) = extract_tool_call("[ get_time ]").expect("matched with whitespace");
        assert_eq!(call.name, "get_time");
    }

    #[test]
    fn fallback_does_not_match_embedded_brackets() {
        // Mixed text containing brackets — should NOT trigger as a
        // tool call. We only accept the bare-name shape when the
        // WHOLE response is just the bracketed name.
        assert!(extract_tool_call("hola [get_time] amigo").is_none());
        assert!(extract_tool_call("Voy a usar [get_time] ahora").is_none());
        assert!(extract_tool_call("[get_time] es mi tool").is_none());
    }

    #[test]
    fn fallback_skips_non_identifier_names() {
        // Names with hyphens or dots aren't valid tool identifiers
        // per our regex (only [a-z_][a-z0-9_]*). Should be ignored.
        assert!(extract_tool_call("[get-time]").is_none());
        assert!(extract_tool_call("[get.time]").is_none());
        assert!(extract_tool_call("[1g]").is_none());
    }

    #[test]
    fn fallback_only_kicks_in_for_short_responses() {
        // Bare-name fallback caps input length at 64 chars. A long
        // response that happens to end with `[get_time]` shouldn't
        // match; longer prompts are more reliable with the primary
        // marker shape.
        let long_with_bracket = format!("{}", "x".repeat(70));
        assert!(extract_tool_call(&long_with_bracket).is_none());
        let long_with_trailing = format!("{} [get_time]", "x".repeat(70));
        assert!(extract_tool_call(&long_with_trailing).is_none());
    }

    #[tokio::test]
    async fn no_marker_returns_raw_response() {
        let engine = engine_with(vec!["Hola!".into()]);
        let r = registry_with(echo_tool());
        let out = chat_with_tools(engine, r, "SYS", "msg", &[]).await.unwrap();
        assert_eq!(out, "Hola!");
    }

    #[tokio::test]
    async fn empty_engine_response_is_empty_string() {
        // If the LLM produces nothing, we propagate that exactly.
        let engine = engine_with(vec![String::new()]);
        let r = registry_with(echo_tool());
        let out = chat_with_tools(engine, r, "SYS", "msg", &[]).await.unwrap();
        assert_eq!(out, "");
    }

    #[tokio::test]
    async fn executes_tool_and_synthesizes_final_answer() {
        // Round 1: LLM emits a marker. Round 2: LLM synthesizes a
        // natural-language answer that mentions the tool result.
        let engine = engine_with(vec![
            "La hora actual: [[TOOL name=\"echo\" args=\"12:34\"]]".into(),
            "Son las 12:34, ¿algo más?".into(),
        ]);
        let r = registry_with(echo_tool());
        let out = chat_with_tools(engine, r, "SYS", "qué hora es?", &[])
            .await
            .unwrap();
        assert_eq!(out, "Son las 12:34, ¿algo más?");
    }

    #[tokio::test]
    async fn truncated_tool_call_json_never_leaks() {
        // Cut off by max_tokens: no parser accepts it, but it is not prose.
        let engine = engine_with(vec![
            r#"{"name": "inform", "arguments": {"type": "function", "function": {"name": "Chiste"#
                .into(),
        ]);
        let r = registry_with(echo_tool());
        let out = chat_with_tools(engine, r, "SYS", "cuéntame un chiste", &[])
            .await
            .unwrap();
        assert_eq!(out, UNKNOWN_TOOL_REPLY);
    }

    #[test]
    fn tool_call_json_detection() {
        assert!(looks_like_tool_call_json(r#"{"name": "x""#));
        assert!(looks_like_tool_call_json(
            "```json\n{\"arguments\": {}}\n```"
        ));
        assert!(!looks_like_tool_call_json("Hola, soy BMO."));
        assert!(!looks_like_tool_call_json("{no es json} pero habla"));
    }

    #[tokio::test]
    async fn unknown_tool_without_text_never_leaks_the_call() {
        // Hailo FC-v1 sometimes answers chit-chat with a JSON call to an
        // invented function; the user must get a friendly reply instead.
        let engine = engine_with(vec![
            r#"{"name": "function", "arguments": {"name": "inform"}}"#.into(),
        ]);
        let r = registry_with(echo_tool());
        let out = chat_with_tools(engine, r, "SYS", "cuéntame un chiste", &[])
            .await
            .unwrap();
        assert_eq!(out, UNKNOWN_TOOL_REPLY);
    }

    #[tokio::test]
    async fn routine_phrase_wins_over_the_greeting() {
        use crate::tools::commands::catalog::Scene;
        use crate::tools::commands::{CatalogStore, ContextSource, DomoticsSlot};
        let dir = std::env::temp_dir().join(format!("bmo-dispatch-routine-{}", std::process::id()));
        let catalog = Arc::new(CatalogStore::load(dir.join("comandos.json")));
        catalog
            .upsert_scene(
                &[],
                None,
                Scene {
                    name: "dormir".into(),
                    phrases: vec!["buenas noches [bmo]".into()],
                    reply: Some("¡Que descanses!".into()),
                    ..Scene::default()
                },
            )
            .await
            .expect("routine");
        let slot: DomoticsSlot = Arc::new(tokio::sync::RwLock::new(None));
        let mut registry = ToolRegistry::new();
        registry.register(Arc::new(
            crate::tools::builtin::domotics::ControlDevice::new(slot.clone()),
        ));
        registry.set_context_source(ContextSource {
            catalog,
            domotics: slot,
        });
        let engine = engine_with(vec!["RESPUESTA DEL LLM".into()]);
        let out = chat_with_tools(engine, Arc::new(registry), "SYS", "Buenas noches, BMO", &[])
            .await
            .unwrap();
        assert_eq!(out, "¡Que descanses!");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn greeting_is_answered_without_the_llm() {
        let engine = engine_with(vec!["RESPUESTA DEL LLM".into()]);
        let r = registry_with(echo_tool());
        let out = chat_with_tools(engine, r, "SYS", "Hola BMO, ¿qué tal?", &[])
            .await
            .unwrap();
        assert_ne!(out, "RESPUESTA DEL LLM");
        assert!(out.contains("BMO"), "{out:?}");
    }

    #[tokio::test]
    async fn time_question_is_answered_without_the_llm() {
        use crate::tools::builtin::get_time::GetTime;
        let engine = engine_with(vec!["RESPUESTA DEL LLM".into()]);
        let mut reg = ToolRegistry::new();
        reg.register(Arc::new(GetTime));
        let out = chat_with_tools(engine, Arc::new(reg), "SYS", "¿Qué hora es?", &[])
            .await
            .unwrap();
        assert_ne!(out, "RESPUESTA DEL LLM");
        assert!(!out.trim().is_empty());
    }

    #[tokio::test]
    async fn other_messages_still_reach_the_llm() {
        use crate::tools::builtin::get_time::GetTime;
        let engine = engine_with(vec!["Un chiste".into()]);
        let mut reg = ToolRegistry::new();
        reg.register(Arc::new(GetTime));
        let out = chat_with_tools(engine, Arc::new(reg), "SYS", "Cuéntame un chiste", &[])
            .await
            .unwrap();
        assert_eq!(out, "Un chiste");
    }

    async fn stream_reply(
        engine: Arc<Mutex<dyn LlmEngine>>,
        registry: Arc<ToolRegistry>,
        message: &str,
    ) -> (String, Vec<String>) {
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let reply = chat_with_tools_streaming(engine, registry, "SYS", message, &[], tx)
            .await
            .unwrap();
        let mut spoken = Vec::new();
        while let Some(s) = rx.recv().await {
            spoken.push(s);
        }
        (reply, spoken)
    }

    fn time_only_registry() -> Arc<ToolRegistry> {
        let mut reg = ToolRegistry::new();
        reg.register(Arc::new(crate::tools::builtin::get_time::GetTime));
        Arc::new(reg)
    }

    #[tokio::test]
    async fn streaming_speaks_prose_sentence_by_sentence() {
        let engine = engine_with(vec!["¡Claro! Aquí va un chiste. Fin.<|im_end|>".into()]);
        let (reply, spoken) =
            stream_reply(engine, time_only_registry(), "Cuéntame un chiste").await;
        assert_eq!(reply, "¡Claro! Aquí va un chiste. Fin.");
        assert_eq!(spoken, vec!["¡Claro!", "Aquí va un chiste.", "Fin."]);
    }

    #[tokio::test]
    async fn streaming_never_speaks_invented_tool_calls() {
        let engine = engine_with(vec![r#"{"name": "inform", "arguments": {}}"#.into()]);
        let (reply, spoken) = stream_reply(engine, time_only_registry(), "Cuéntame algo").await;
        assert_eq!(reply, UNKNOWN_TOOL_REPLY);
        assert_eq!(spoken, vec![UNKNOWN_TOOL_REPLY.to_string()]);
    }

    #[tokio::test]
    async fn streaming_sends_deterministic_replies_in_one_piece() {
        let engine = engine_with(vec!["RESPUESTA DEL LLM".into()]);
        let (reply, spoken) = stream_reply(engine, time_only_registry(), "¿Qué hora es?").await;
        assert_eq!(spoken, vec![reply.clone()]);
        assert_ne!(reply, "RESPUESTA DEL LLM");
    }

    #[tokio::test]
    async fn streaming_with_model_tools_uses_the_tool_path() {
        // `echo` is offered to the model, so its reply must be parsed for
        // tool calls before anything is spoken.
        let engine = engine_with(vec![
            "Son las 12:34. ¿Algo más?".into(),
            "[[TOOL name=\"echo\" args=\"12:34\"]]".into(),
        ]);
        let (reply, spoken) = stream_reply(engine, registry_with(echo_tool()), "dime algo").await;
        assert_eq!(reply, "Son las 12:34. ¿Algo más?");
        assert_eq!(spoken, vec![reply]);
    }

    #[tokio::test]
    async fn unknown_tool_degrades_cleanly() {
        // LLM emits a marker for a tool that isn't registered. We
        // should NOT propagate the marker to the user; we should
        // return whatever else the LLM said around it.
        let engine = engine_with(vec![
            "No tengo esa herramienta.[[TOOL name=\"ghost\" args=\"x\"]]Fin.".into(),
        ]);
        let r = registry_with(echo_tool());
        let out = chat_with_tools(engine, r, "SYS", "msg", &[]).await.unwrap();
        assert!(!out.contains("[[TOOL"));
        assert!(out.contains("No tengo esa herramienta"));
        assert!(out.contains("Fin"));
    }

    #[tokio::test]
    async fn tool_execution_failure_degrades_cleanly() {
        let engine = engine_with(vec!["Hago la cosa.[[TOOL name=\"fail\" args=\"\"]]".into()]);
        let r = registry_with(failing_tool());
        let out = chat_with_tools(engine, r, "SYS", "msg", &[]).await.unwrap();
        assert!(!out.contains("[[TOOL"));
        assert!(out.contains("[Error al ejecutar fail"));
        assert!(out.contains("kaboom"));
    }

    #[tokio::test]
    async fn tool_timeout_degrades_cleanly() {
        // Don't make the test suite wait 5s+ — the timeout is 5s by
        // design; we accept the wait for the test. Suite cost: ~5s.
        let engine = engine_with(vec!["Esto tardará.[[TOOL name=\"slow\" args=\"\"]]".into()]);
        let r = registry_with(slow_tool());
        let start = std::time::Instant::now();
        let out = chat_with_tools(engine, r, "SYS", "msg", &[]).await.unwrap();
        let elapsed = start.elapsed();
        assert!(
            elapsed < Duration::from_secs(8),
            "should bail at the 5s timeout, took {elapsed:?}"
        );
        assert!(!out.contains("[[TOOL"));
        assert!(out.contains("excedió el tiempo"));
    }

    #[tokio::test]
    async fn empty_registry_is_identical_to_no_tools_path() {
        // No tools registered → prompt_block is empty → behavior should
        // be: emit raw response. This is the Commit-2 safety check.
        let engine = engine_with(vec!["Hola!".into()]);
        let r = Arc::new(ToolRegistry::new());
        let out = chat_with_tools(engine, r, "SYS", "msg", &[]).await.unwrap();
        assert_eq!(out, "Hola!");
    }
}
