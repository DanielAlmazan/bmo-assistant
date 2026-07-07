//! Pure-function extraction of the assistant's completion from llama-cli
//! stdout (b4500 with `-no-cnv --no-display-prompt`).
//!
//! The engine runs in two prompt modes:
//!
//! * **Anchor mode** — the legacy `Conversación / Tú respondes:` style.
//!   We slice everything after the anchor and drop noise lines.
//! * **ChatML mode** — the model's continuation follows the prompt that
//!   ends with `<|im_start|>assistant\n`.  llama-cli prints its
//!   diagnostics, then a blank line, then the generated text.  We
//!   truncate the whole output at the first EOS token we find, then
//!   take the chunk after the last blank line, and join.
//!
//! On top of the structural filtering, we strip any *trailing* literal
//! end-of-turn markers the small model occasionally emits (e.g.
//! `[end of text]`) which the BPE tokenizer decoded as plain text instead
//! of as the corresponding special token.

const EOS_TOKENS: &[&str] = &["<|im_start|>", "<|im_end|>", "<|endoftext|>"];

/// Trailing markers we strip from the end of the joined response.
/// Case-insensitive match; these come from BPE-decoded EOS artifacts.
const TRAILING_MARKERS: &[&str] = &[
    "[end of text]",
    "[endoftext]",
    "[end_of_text]",
    "[end of message]",
    "[end]",
    "</s>",
    "<|im_end|>",
    "<|endoftext|>",
];

/// Drop llama-cli's trailing perf report from `s`, if any.
fn trim_perf_block(s: &str) -> &str {
    match s.find("llama_perf_") {
        Some(i) => &s[..i],
        None => s,
    }
}

/// Cut `s` at the first EOS-like token. Returns the slice BEFORE the
/// token; if no token is present, returns the whole input.
fn truncate_at_eos(s: &str) -> &str {
    let pos = EOS_TOKENS
        .iter()
        .filter_map(|tok| s.find(tok))
        .min();
    match pos {
        Some(p) => &s[..p],
        None => s,
    }
}

/// Find `anchor` in `stdout` (last occurrence) and return the trimmed
/// slice that comes after it.
fn find_anchor<'a>(stdout: &'a str, anchor: &str) -> Option<&'a str> {
    let pos = stdout.rfind(anchor)?;
    Some(stdout[pos + anchor.len()..].trim_start())
}

/// Should `line` be excluded from the assistant's reply?
fn is_noise_line(line: &str) -> bool {
    let t = line.trim();
    t.is_empty()
        || t == "assistant"
        || t.starts_with("> EOF")
        || t.starts_with("<|im_start|>")
        || t.starts_with("<|im_end|>")
        || t.starts_with("<|endoftext|>")
}

/// Join the non-noise lines of `s` into one space-separated string.
fn join_clean(s: &str) -> String {
    s.lines()
        .map(str::trim)
        .filter(|l| !is_noise_line(l))
        .collect::<Vec<_>>()
        .join(" ")
        .trim()
        .to_string()
}

/// Pick the last non-noise line of `s`. Safety-net fallback.
fn last_clean_line(s: &str) -> Option<&str> {
    s.lines()
        .rev()
        .map(str::trim)
        .find(|l| !is_noise_line(l))
}

/// Strip any trailing literal EOS marker (case-insensitive) glued to the
/// end of `s`, including any whitespace before it.
fn strip_trailing_marker(s: &str) -> String {
    let trimmed = s.trim_end_matches(|c: char| c.is_whitespace() || c == '*');
    let lower = trimmed.to_lowercase();
    for marker in TRAILING_MARKERS {
        let ml = marker.to_lowercase();
        if lower.ends_with(&ml) {
            let end = trimmed.len() - marker.len();
            return trimmed[..end]
                .trim_end_matches(|c: char| c.is_whitespace() || c == '*')
                .to_string();
        }
    }
    trimmed.to_string()
}

/// join_clean + strip_trailing_marker in one call.
fn clean_response(body: &str) -> String {
    strip_trailing_marker(&join_clean(body))
}

/// Best-effort extraction of the assistant's completion from `stdout`.
///
/// Returns the trimmed completion string, or empty when no answer can
/// be found. Callers should treat empty as an error.
pub fn extract_completion(stdout: &str) -> String {
    // Order matters:
    // 1. Drop llama-cli's trailing perf report (always at the bottom).
    let stdout = trim_perf_block(stdout);
    // 2. Truncate at the FIRST EOS token the model emitted. This is
    //    what tells us where the assistant's reply actually ends —
    //    otherwise a spurious `<|im_end|>` line would split the body.
    let stdout = truncate_at_eos(stdout);

    // Anchor branch (legacy conversational prompts).
    if let Some(rest) = find_anchor(stdout, "Tú respondes:") {
        return clean_response(rest);
    }
    if let Some(rest) = find_anchor(stdout, "Respuesta:") {
        return clean_response(rest);
    }

    // ChatML branch: model output follows a blank-line separator. Take
    // the LAST blank-line position (within the truncated chunk) so we
    // skip everything diagnostics-related.
    if let Some(p) = stdout.rfind("\n\n").map(|i| i + 2) {
        if p < stdout.len() {
            return clean_response(&stdout[p..]);
        }
    }

    // No clear boundary — take the last non-noise line. Useful for
    // synthetic test inputs and pathological outputs.
    strip_trailing_marker(last_clean_line(stdout).unwrap_or(""))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_string_yields_empty() {
        assert_eq!(extract_completion(""), "");
    }

    #[test]
    fn extracts_after_tu_respondes_anchor() {
        let s = "\
Conversación:
- Humano: Hola
- Tú: Hola humano

Ahora el humano pregunta: Hola
Tú respondes: Hola, qué tal?
llama_perf_sampler_print: ...";
        let got = extract_completion(s);
        assert_eq!(got, "Hola, qué tal?", "got: {got:?}");
    }

    #[test]
    fn extracts_after_respuesta_anchor_when_no_tu_respondes() {
        let s = "Pregunta: qué hora es?\nRespuesta: Son las tres.\n";
        assert_eq!(extract_completion(s), "Son las tres.");
    }

    #[test]
    fn trims_trailing_perf_block() {
        let s = "Tú respondes: Hola\nllama_perf_sampler_print: a\nllama_perf_context_print: b";
        assert_eq!(extract_completion(s), "Hola");
    }

    #[test]
    fn filters_out_prompt_echo_lines() {
        let s = "\
Conversación: - Humano: Hola / - Tú: Hola / Ahora el humano pregunta: Qué hora es? / Tú respondes: Son las cinco
";
        assert_eq!(extract_completion(s), "Son las cinco");
    }

    #[test]
    fn filters_standalone_assistant_marker_line() {
        let s = "Tú respondes:\nassistant\nSoy la respuesta.\n";
        let got = extract_completion(s);
        assert!(
            got.starts_with("Soy la respuesta."),
            "extractor should skip the bare 'assistant' line — got: {got:?}"
        );
    }

    #[test]
    fn falls_back_to_last_meaningful_line_when_no_anchor() {
        let s = "main: load the model\nsample stuff\nSoy la respuesta limpia.";
        assert_eq!(extract_completion(s), "Soy la respuesta limpia.");
    }

    #[test]
    fn chatml_takes_content_after_blank_line() {
        let s = "\
main: load the model
print_info: ...
generate: n_ctx = 512

 Mi respuesta en varias líneas.
Puede ser larga.
llama_perf_sampler_print: ...";
        let got = extract_completion(s);
        assert_eq!(got, "Mi respuesta en varias líneas. Puede ser larga.");
    }

    #[test]
    fn strips_stray_im_end_token_in_chatml_continuation() {
        let s = "\
main: ... diagnostics ...

 Mi respuesta útil.

<|im_end|>
llama_perf_sampler_print: ...";
        let got = extract_completion(s);
        assert!(
            got.starts_with("Mi respuesta útil."),
            "got: {got:?}"
        );
        assert!(!got.contains("<|im_end|>"));
    }

    #[test]
    fn strips_stray_im_start_token_on_continuation() {
        let s = "main:...\n\nMi respuesta útil.\n<|im_start|>user\n<|im_end|>\n";
        assert_eq!(extract_completion(s), "Mi respuesta útil.");
    }

    #[test]
    fn eos_in_middle_of_response_truncates() {
        let s = "main:...\n\nPrimera parte.\n<|im_end|>\nSegunda parte sin contexto.\n";
        let got = extract_completion(s);
        assert_eq!(got, "Primera parte.");
    }

    // ---- Trailing-marker regression (user-reported 2026-07-07) ----

    #[test]
    fn strips_glued_end_of_text_marker_lowercase() {
        // The model emits the literal text "[end of text]" in the same
        // line as its reply. We strip it cleanly.
        let s = "main: ...\n\n¡Hola! ¿Cómo estás? ¿Qué tal tu día? Estoy aquí para ayudarte. [end of text]\nllama_perf_sampler_print:";
        assert_eq!(
            extract_completion(s),
            "¡Hola! ¿Cómo estás? ¿Qué tal tu día? Estoy aquí para ayudarte."
        );
    }

    #[test]
    fn strips_glued_end_of_text_marker_capitalizations() {
        for variant in ["[End of Text]", "[END OF TEXT]", "[end of TEXT]"] {
            let s = format!(
                "main: ...\n\nMi respuesta útil. {variant}\nllama_perf_sampler_print:"
            );
            let got = extract_completion(&s);
            assert_eq!(got, "Mi respuesta útil.", "variant: {variant}");
        }
    }

    #[test]
    fn strips_trailing_im_end_with_space() {
        let s = "main: ...\n\n¡Claro! <|im_end|>\nperf";
        let got = extract_completion(s);
        assert_eq!(got, "¡Claro!");
    }

    #[test]
    fn leaves_marker_in_middle_intact() {
        // Markers should only be stripped at the END — not when they
        // appear legitimately in the middle of a reply.
        let s = "main: ...\n\nA veces digo [end of text] en mitad.\nMás texto.\nperf";
        let got = extract_completion(s);
        assert!(
            got.starts_with("A veces digo [end of text] en mitad."),
            "got: {got:?}"
        );
    }
}
