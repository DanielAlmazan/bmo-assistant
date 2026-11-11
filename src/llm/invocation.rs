//! Pure builder for the argv vector we hand to `llama-cli`.
//!
//! We deliberately keep this *pure* (no I/O, no side effects, no logging)
//! for two reasons:
//!
//! 1. Easy to unit-test the exact flags, so flag regressions like
//!    `-no-warmup` (which doesn't exist in b4500) are caught before they
//!    reach `cargo build`.
//! 2. The flags are pinned to the llama.cpp version baked into our
//!    `tools/llama-cli`. When we upgrade the binary we touch only this file
//!    and re-run the tests.

use std::ffi::OsString;
use std::path::Path;

/// Parameters for one invocation. Caller holds the prompt, the model and
/// binary paths are passed into `build_args`.
#[derive(Debug, Clone)]
pub struct Invocation {
    pub prompt: String,
    pub max_tokens: u32,
    pub n_threads: u32,
    pub temperature: f32,
    pub context_size: u32,
}

impl Invocation {
    pub fn new(prompt: impl Into<String>) -> Self {
        Self {
            prompt: prompt.into(),
            max_tokens: 256,
            n_threads: 4,
            temperature: 0.7,
            context_size: 2048,
        }
    }

    #[cfg(test)]
    pub fn with_max_tokens(mut self, n: u32) -> Self {
        self.max_tokens = n;
        self
    }

    pub fn with_context_size(mut self, n: u32) -> Self {
        self.context_size = n;
        self
    }

    /// Build the complete argv for `llama-cli b4500`.
    ///
    /// Flag choices (and why) — verify against `llama-cli --help` after any
    /// upgrade:
    ///
    /// | flag                       | reason                                      |
    /// |----------------------------|---------------------------------------------|
    /// | `-m MODEL`                 | GGUF to load                                |
    /// | `-n MAX`                   | generation cap                               |
    /// | `-t N`                     | CPU thread count                            |
    /// | `--temp T`                 | sampling temperature                        |
    /// | `-c CONTEXT`               | KV-cache / context window                   |
    /// | `-ngl 0`                   | force CPU (Pi has no working GPU for ggml)  |
    /// | `--single-turn`             | exit after one response                     |
    /// | `--no-display-prompt`      | so stdout = completion only                 |
    /// | `-p PROMPT`                | the actual prompt                           |
    pub fn build_args(&self, binary: &Path, model: &Path) -> Vec<OsString> {
        let a = |s: &str| OsString::from(s);
        let p = |p: &Path| p.as_os_str().to_os_string();

        vec![
            p(binary),
            a("-m"),
            p(model),
            a("-n"),
            a(&self.max_tokens.to_string()),
            a("-t"),
            a(&self.n_threads.to_string()),
            a("--temp"),
            a(&format!("{:.1}", self.temperature)),
            a("-c"),
            a(&self.context_size.to_string()),
            a("-ngl"),
            a("0"),
            a("--single-turn"),
            a("--no-display-prompt"),
            a("-p"),
            a(&self.prompt),
        ]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn b() -> std::path::PathBuf {
        std::path::PathBuf::from("/bin/llama-cli")
    }
    fn m() -> std::path::PathBuf {
        std::path::PathBuf::from("/models/q.gguf")
    }

    #[test]
    fn args_open_with_binary_path() {
        let args = Invocation::new("hi").build_args(&b(), &m());
        assert_eq!(args[0], "/bin/llama-cli");
    }

    #[test]
    fn args_contain_model_flag_immediately_after_binary() {
        let args = Invocation::new("hi").build_args(&b(), &m());
        assert_eq!(args[1], "-m");
        assert_eq!(args[2], "/models/q.gguf");
    }

    #[test]
    fn args_have_required_invariants() {
        let args = Invocation::new("hi").build_args(&b(), &m());
        let s: Vec<String> = args
            .iter()
            .map(|o| o.to_string_lossy().into_owned())
            .collect();

        // The subprocess must exit after one generated response.
        assert!(s.contains(&"--single-turn".to_string()));
        // Must not echo the prompt into stdout.
        assert!(s.contains(&"--no-display-prompt".to_string()));
        // Must keep GPU off so we don't pay the offload tax.
        let ng = s.iter().position(|x| x == "-ngl").expect("-ngl present");
        assert_eq!(s[ng + 1], "0");
    }

    #[test]
    fn prompt_is_last_arg() {
        let args = Invocation::new("HELLO_PROMPT").build_args(&b(), &m());
        let last_two = &args[args.len() - 2..];
        assert_eq!(last_two[0], "-p");
        assert_eq!(last_two[1], "HELLO_PROMPT");
    }

    #[test]
    fn max_tokens_overrides_default() {
        let args = Invocation::new("hi")
            .with_max_tokens(64)
            .build_args(&b(), &m());
        let s: Vec<String> = args
            .iter()
            .map(|o| o.to_string_lossy().into_owned())
            .collect();
        let i = s.iter().position(|x| x == "-n").expect("-n present");
        assert_eq!(s[i + 1], "64");
    }
}
