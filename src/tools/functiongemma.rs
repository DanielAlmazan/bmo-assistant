//! FunctionGemma tool-routing adapter.
//!
//! FunctionGemma is a small model trained to turn a user request into a
//! structured function call. It is intentionally used only as a router: BMO's
//! main LLM remains responsible for normal conversation and for any response
//! that needs a synthesis pass after tool execution.
//!
//! The prompt and call grammar follow Google's FunctionGemma documentation.
//! The router is opt-in through `BMO_TOOL_ROUTER=functiongemma`; an unavailable
//! model or a malformed response always falls back to the normal LLM path.

use std::io::Read;
use std::path::PathBuf;
use std::process::{Command, Stdio};

use serde_json::{Map, Number, Value};
use thiserror::Error;

use super::ToolRegistry;

const ROUTER_SELECTOR: &str = "functiongemma";
const DEFAULT_BINARY: &str = "/home/bmo/bmo-ai/tools/llama-cli";
const DEFAULT_MODEL: &str = "/home/bmo/bmo-ai/models/functiongemma/functiongemma-270m-it-q8_0.gguf";
const MAX_PROMPT_BYTES: usize = 32 * 1024;
const MAX_RESPONSE_BYTES: usize = 8 * 1024;
const MAX_STDERR_BYTES: usize = 16 * 1024;
const MAX_TOOL_NAME_BYTES: usize = 64;
const MAX_STRING_BYTES: usize = 4 * 1024;

/// One validated FunctionGemma function call.
#[derive(Debug, Clone, PartialEq)]
pub struct FunctionGemmaCall {
    /// Registered tool identifier.
    pub name: String,
    /// Arguments re-encoded as compact JSON for BMO's existing tool trait.
    pub args: String,
}

/// Failures while rendering or running the optional FunctionGemma router.
#[derive(Debug, Error)]
pub enum FunctionGemmaError {
    #[error("FunctionGemma prompt exceeds {MAX_PROMPT_BYTES} bytes")]
    PromptTooLarge,
    #[error("FunctionGemma model not found at {0}")]
    MissingModel(PathBuf),
    #[error("FunctionGemma runner not found at {0}")]
    MissingRunner(PathBuf),
    #[error("failed to start FunctionGemma runner: {0}")]
    Spawn(#[from] std::io::Error),
    #[error("FunctionGemma runner did not expose {0}")]
    MissingPipe(&'static str),
    #[error("FunctionGemma {0} reader thread panicked")]
    ReaderPanicked(&'static str),
    #[error("FunctionGemma runner exited {status}: {stderr}")]
    RunnerFailed { status: String, stderr: String },
    #[error("FunctionGemma output is not valid UTF-8: {0}")]
    InvalidUtf8(#[from] std::string::FromUtf8Error),
    #[error("invalid FunctionGemma schema: {0}")]
    InvalidSchema(String),
}

/// Optional subprocess-backed FunctionGemma router.
#[derive(Debug, Clone)]
pub struct FunctionGemmaRouter {
    binary: PathBuf,
    model: PathBuf,
}

impl FunctionGemmaRouter {
    /// Return a router only when the explicit experimental selector is enabled.
    pub fn from_env() -> Option<Self> {
        let enabled = std::env::var("BMO_TOOL_ROUTER")
            .map(|value| value.eq_ignore_ascii_case(ROUTER_SELECTOR))
            .unwrap_or(false);
        if !enabled {
            return None;
        }

        let binary = std::env::var("FUNCTIONGEMMA_BIN")
            .map(PathBuf::from)
            .unwrap_or_else(|_| PathBuf::from(DEFAULT_BINARY));
        let model = std::env::var("FUNCTIONGEMMA_MODEL")
            .map(PathBuf::from)
            .unwrap_or_else(|_| PathBuf::from(DEFAULT_MODEL));
        Some(Self { binary, model })
    }

    /// Ask FunctionGemma to select at most one tool for `user_message`.
    ///
    /// `Ok(None)` means the model returned ordinary text, malformed output, or
    /// no call; callers must continue through the conversational LLM. The
    /// router never executes the call itself.
    pub fn route(
        &self,
        registry: &ToolRegistry,
        user_message: &str,
    ) -> Result<Option<FunctionGemmaCall>, FunctionGemmaError> {
        // Nothing to route: every tool is either absent or answered by its
        // deterministic intent matcher. Skipping here avoids a ~6 s
        // llama-cli run that could only answer "no tool".
        if registry.model_tool_names().is_empty() {
            return Ok(None);
        }
        if !self.binary.is_file() {
            return Err(FunctionGemmaError::MissingRunner(self.binary.clone()));
        }
        if !self.model.is_file() {
            return Err(FunctionGemmaError::MissingModel(self.model.clone()));
        }

        let prompt = build_prompt(registry, user_message)?;
        let model = self.model.to_string_lossy();
        let mut child = Command::new(&self.binary)
            .args([
                "-m",
                model.as_ref(),
                "-n",
                "128",
                "-t",
                "4",
                "--temp",
                "0.0",
                "-c",
                "1024",
                "-ngl",
                "0",
                "--single-turn",
                "--simple-io",
                "--no-display-prompt",
                "--no-show-timings",
                "--reverse-prompt",
                "<start_function_response>",
                "-p",
                &prompt,
            ])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()?;
        let stdout = child
            .stdout
            .take()
            .ok_or(FunctionGemmaError::MissingPipe("stdout"))?;
        let stderr = child
            .stderr
            .take()
            .ok_or(FunctionGemmaError::MissingPipe("stderr"))?;
        let stdout_reader = std::thread::spawn(move || read_limited(stdout, MAX_RESPONSE_BYTES));
        let stderr_reader = std::thread::spawn(move || read_limited(stderr, MAX_STDERR_BYTES));
        let status = child.wait()?;
        let stdout = stdout_reader
            .join()
            .map_err(|_| FunctionGemmaError::ReaderPanicked("stdout"))??;
        let stderr = stderr_reader
            .join()
            .map_err(|_| FunctionGemmaError::ReaderPanicked("stderr"))??;

        if !status.success() {
            let stderr = String::from_utf8_lossy(&stderr)
                .lines()
                .rev()
                .filter(|line| !line.trim().is_empty())
                .take(5)
                .collect::<Vec<_>>()
                .into_iter()
                .rev()
                .collect::<Vec<_>>()
                .join(" | ");
            return Err(FunctionGemmaError::RunnerFailed {
                status: status.to_string(),
                stderr,
            });
        }

        let text = String::from_utf8(stdout)?;
        Ok(parse_function_call(&text).filter(|call| registry.get(&call.name).is_some()))
    }
}

/// Read at most `limit` bytes plus one sentinel byte from a process pipe.
///
/// `Command::output()` buffers without a cap. Router output is model-generated
/// and therefore untrusted, so this keeps its memory cost bounded even if a
/// misconfigured runner ignores the generation limit.
fn read_limited(mut reader: impl Read, limit: usize) -> std::io::Result<Vec<u8>> {
    let mut bytes = Vec::with_capacity(limit.min(1024));
    reader
        .by_ref()
        .take((limit + 1) as u64)
        .read_to_end(&mut bytes)?;
    if bytes.len() > limit {
        return Err(std::io::Error::other(
            "FunctionGemma process output exceeded limit",
        ));
    }
    Ok(bytes)
}

/// Build a FunctionGemma-native prompt from BMO's registered tools.
pub fn build_prompt(
    registry: &ToolRegistry,
    user_message: &str,
) -> Result<String, FunctionGemmaError> {
    let mut prompt = String::from("<bos><start_of_turn>developer\n");
    // This exact activation phrase is required by FunctionGemma's official
    // template. Paraphrasing it makes the 270M model answer in plain text
    // instead of entering its function-calling mode.
    prompt.push_str("You are a model that can do function calling with the following functions");

    for name in registry.model_tool_names() {
        let Some(tool) = registry.get(name) else {
            continue;
        };
        validate_identifier(tool.name())?;
        let description = escape_string(tool.router_description())?;
        let parameters = render_value(&tool.parameter_json_schema(), None)?;
        prompt.push_str("<start_function_declaration>declaration:");
        prompt.push_str(tool.name());
        prompt.push_str("{description:");
        prompt.push_str(&description);
        prompt.push_str(",parameters:");
        prompt.push_str(&parameters);
        prompt.push_str("}<end_function_declaration>");
    }

    prompt.push_str("<end_of_turn>\n<start_of_turn>user\n");
    prompt.push_str(user_message);
    if let Some(hint) = english_intent_hint(user_message) {
        prompt.push_str("\n\nEnglish intent: ");
        prompt.push_str(hint);
    }
    prompt.push_str("<end_of_turn>\n<start_of_turn>model\n");

    if prompt.len() > MAX_PROMPT_BYTES {
        return Err(FunctionGemmaError::PromptTooLarge);
    }
    Ok(prompt)
}

/// Supply a small English semantic bridge for the current Spanish-only tool.
///
/// FunctionGemma 270M reliably learns the call grammar but does not reliably
/// map Spanish time questions to an English-named tool. This is deliberately
/// deterministic and narrow: unknown intents remain untouched and fall back
/// to BMO's conversational model.
fn english_intent_hint(user_message: &str) -> Option<&'static str> {
    let lower = user_message.to_lowercase();
    [
        "hora",
        "fecha",
        "día de la semana",
        "dia de la semana",
        "día del mes",
        "dia del mes",
        "qué mes",
        "que mes",
    ]
    .iter()
    .any(|needle| lower.contains(needle))
    .then_some("The user asks for the current time, date, weekday, month, or day of month.")
}

fn render_value(value: &Value, key: Option<&str>) -> Result<String, FunctionGemmaError> {
    match value {
        Value::Null => Ok("null".to_string()),
        Value::Bool(value) => Ok(value.to_string()),
        Value::Number(value) => Ok(value.to_string()),
        Value::String(value) => {
            let value = if key == Some("type") {
                value.to_ascii_uppercase()
            } else {
                value.clone()
            };
            escape_string(&value)
        }
        Value::Array(items) => {
            let mut rendered = Vec::with_capacity(items.len());
            for item in items {
                rendered.push(render_value(item, None)?);
            }
            Ok(format!("[{}]", rendered.join(",")))
        }
        Value::Object(object) => render_object(object),
    }
}

fn render_object(object: &Map<String, Value>) -> Result<String, FunctionGemmaError> {
    let mut rendered = Vec::with_capacity(object.len());
    for (key, value) in object {
        validate_identifier(key)?;
        rendered.push(format!("{key}:{}", render_value(value, Some(key))?));
    }
    Ok(format!("{{{}}}", rendered.join(",")))
}

fn escape_string(value: &str) -> Result<String, FunctionGemmaError> {
    if value.len() > MAX_STRING_BYTES || value.contains("<escape>") {
        return Err(FunctionGemmaError::InvalidSchema(
            "string value is too long or contains a reserved token".to_string(),
        ));
    }
    Ok(format!("<escape>{value}<escape>"))
}

fn validate_identifier(value: &str) -> Result<(), FunctionGemmaError> {
    let valid = !value.is_empty()
        && value.len() <= MAX_TOOL_NAME_BYTES
        && value.chars().enumerate().all(|(index, ch)| match index {
            0 => ch.is_ascii_alphabetic() || ch == '_',
            _ => ch.is_ascii_alphanumeric() || ch == '_',
        });
    if valid {
        Ok(())
    } else {
        Err(FunctionGemmaError::InvalidSchema(format!(
            "invalid identifier {value:?}"
        )))
    }
}

/// Parse exactly one FunctionGemma call from an inference response.
pub fn parse_function_call(text: &str) -> Option<FunctionGemmaCall> {
    if text.len() > MAX_RESPONSE_BYTES {
        return None;
    }
    const START: &str = "<start_function_call>call:";
    const END: &str = "<end_function_call>";

    let start = text.find(START)?;
    let call_start = start + START.len();
    let end_rel = text[call_start..].find(END)?;
    let call_end = call_start + end_rel;
    if text[call_end + END.len()..].contains(START) {
        // BMO's dispatcher intentionally executes a single call per turn.
        return None;
    }

    let body = text[call_start..call_end].trim();
    let open = body.find('{')?;
    let name = body[..open].trim();
    validate_identifier(name).ok()?;
    let mut parser = ArgumentsParser::new(&body[open..]);
    let arguments = parser.parse_object().ok()?;
    parser.skip_whitespace();
    if !parser.is_finished() {
        return None;
    }
    let args = serde_json::to_string(&Value::Object(arguments)).ok()?;
    Some(FunctionGemmaCall {
        name: name.to_string(),
        args,
    })
}

struct ArgumentsParser<'a> {
    input: &'a str,
    index: usize,
}

impl<'a> ArgumentsParser<'a> {
    fn new(input: &'a str) -> Self {
        Self { input, index: 0 }
    }

    fn parse_object(&mut self) -> Result<Map<String, Value>, ()> {
        self.expect('{')?;
        let mut object = Map::new();
        self.skip_whitespace();
        if self.consume('}') {
            return Ok(object);
        }
        loop {
            let key = self.parse_identifier()?;
            self.expect(':')?;
            let value = self.parse_value()?;
            if object.insert(key, value).is_some() {
                return Err(());
            }
            self.skip_whitespace();
            if self.consume('}') {
                return Ok(object);
            }
            self.expect(',')?;
        }
    }

    fn parse_array(&mut self) -> Result<Vec<Value>, ()> {
        self.expect('[')?;
        let mut values = Vec::new();
        self.skip_whitespace();
        if self.consume(']') {
            return Ok(values);
        }
        loop {
            values.push(self.parse_value()?);
            self.skip_whitespace();
            if self.consume(']') {
                return Ok(values);
            }
            self.expect(',')?;
        }
    }

    fn parse_value(&mut self) -> Result<Value, ()> {
        self.skip_whitespace();
        if self.starts_with("<escape>") {
            return self.parse_escaped_string().map(Value::String);
        }
        match self.peek() {
            Some('{') => self.parse_object().map(Value::Object),
            Some('[') => self.parse_array().map(Value::Array),
            _ => self.parse_scalar(),
        }
    }

    fn parse_escaped_string(&mut self) -> Result<String, ()> {
        self.consume_prefix("<escape>")?;
        let rest = &self.input[self.index..];
        let end = rest.find("<escape>").ok_or(())?;
        let value = &rest[..end];
        if value.len() > MAX_STRING_BYTES {
            return Err(());
        }
        self.index += end + "<escape>".len();
        Ok(value.to_string())
    }

    fn parse_scalar(&mut self) -> Result<Value, ()> {
        let start = self.index;
        while let Some(ch) = self.peek() {
            if matches!(ch, ',' | '}' | ']' | ' ' | '\n' | '\r' | '\t') {
                break;
            }
            self.index += ch.len_utf8();
        }
        let token = &self.input[start..self.index];
        match token {
            "true" => Ok(Value::Bool(true)),
            "false" => Ok(Value::Bool(false)),
            "null" => Ok(Value::Null),
            _ => token.parse::<Number>().map(Value::Number).map_err(|_| ()),
        }
    }

    fn parse_identifier(&mut self) -> Result<String, ()> {
        self.skip_whitespace();
        let start = self.index;
        while let Some(ch) = self.peek() {
            if ch.is_ascii_alphanumeric() || ch == '_' {
                self.index += ch.len_utf8();
            } else {
                break;
            }
        }
        let identifier = &self.input[start..self.index];
        validate_identifier(identifier).map_err(|_| ())?;
        Ok(identifier.to_string())
    }

    fn expect(&mut self, expected: char) -> Result<(), ()> {
        self.skip_whitespace();
        if self.consume(expected) {
            Ok(())
        } else {
            Err(())
        }
    }

    fn consume(&mut self, expected: char) -> bool {
        if self.peek() == Some(expected) {
            self.index += expected.len_utf8();
            true
        } else {
            false
        }
    }

    fn consume_prefix(&mut self, prefix: &str) -> Result<(), ()> {
        if self.input[self.index..].starts_with(prefix) {
            self.index += prefix.len();
            Ok(())
        } else {
            Err(())
        }
    }

    fn starts_with(&self, prefix: &str) -> bool {
        self.input[self.index..].starts_with(prefix)
    }

    fn skip_whitespace(&mut self) {
        while let Some(ch) = self.peek() {
            if ch.is_whitespace() {
                self.index += ch.len_utf8();
            } else {
                break;
            }
        }
    }

    fn peek(&self) -> Option<char> {
        self.input[self.index..].chars().next()
    }

    fn is_finished(&self) -> bool {
        self.index == self.input.len()
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;
    use crate::tools::{Tool, ToolError};

    struct TestTool;

    #[async_trait::async_trait]
    impl Tool for TestTool {
        fn name(&self) -> &'static str {
            "set_light"
        }
        fn description(&self) -> &'static str {
            "Turn one known light on or off."
        }
        fn parameter_schema(&self) -> &'static str {
            "unused"
        }
        fn parameter_json_schema(&self) -> Value {
            serde_json::json!({
                "type": "object",
                "properties": {
                    "name": {"type": "string"},
                    "on": {"type": "boolean"}
                },
                "required": ["name", "on"]
            })
        }
        async fn execute(&self, _args: &str) -> Result<String, ToolError> {
            Ok(String::new())
        }
    }

    fn registry() -> ToolRegistry {
        let mut registry = ToolRegistry::new();
        registry.register(Arc::new(TestTool));
        registry
    }

    #[test]
    fn prompt_uses_functiongemma_control_tokens() {
        let prompt = build_prompt(&registry(), "enciende la luz del pasillo").expect("prompt");
        assert!(prompt.starts_with("<bos><start_of_turn>developer\n"));
        assert!(
            prompt.contains(
                "You are a model that can do function calling with the following functions"
            )
        );
        assert!(prompt.contains("<start_function_declaration>declaration:set_light{"));
        assert!(prompt.contains("type:<escape>OBJECT<escape>"));
        assert!(prompt.contains("<start_of_turn>user\nenciende la luz del pasillo"));
        assert!(prompt.ends_with("<start_of_turn>model\n"));
    }

    #[test]
    fn time_requests_receive_an_english_intent_hint() {
        let prompt = build_prompt(&registry(), "qué hora es?").expect("prompt");
        assert!(prompt.contains("English intent: The user asks for the current time"));
    }

    #[test]
    fn chitchat_does_not_receive_an_intent_hint() {
        let prompt = build_prompt(&registry(), "hola BMO").expect("prompt");
        assert!(!prompt.contains("English intent:"));
    }

    #[test]
    fn parses_string_boolean_and_nested_arguments() {
        let raw = "<start_function_call>call:set_light{name:<escape>luz del pasillo<escape>,on:true,options:{delay:2}}<end_function_call><start_function_response>";
        let call = parse_function_call(raw).expect("call");
        assert_eq!(call.name, "set_light");
        assert_eq!(
            call.args,
            r#"{"name":"luz del pasillo","on":true,"options":{"delay":2}}"#
        );
    }

    #[test]
    fn rejects_multiple_calls() {
        let raw = "<start_function_call>call:first{}<end_function_call><start_function_call>call:second{}<end_function_call>";
        assert!(parse_function_call(raw).is_none());
    }

    #[test]
    fn rejects_unterminated_escaped_value() {
        let raw = "<start_function_call>call:set_light{name:<escape>pasillo}<end_function_call>";
        assert!(parse_function_call(raw).is_none());
    }

    #[test]
    fn bounded_reader_rejects_oversized_process_output() {
        let reader = std::io::Cursor::new(b"12345".to_vec());
        assert!(read_limited(reader, 4).is_err());
    }
}
