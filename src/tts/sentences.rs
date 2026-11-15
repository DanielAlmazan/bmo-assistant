//! Split a streamed LLM reply into sentences that can be spoken one by one.
//!
//! BMO starts synthesizing and playing the first sentence while the model
//! is still writing the rest, so time to first audio is the time to the
//! first sentence instead of the time to the whole reply.
//!
//! Two guards keep things that are not speech out of the speaker:
//! - A reply that starts like a tool call or markup (`{`, `[`, a code fence,
//!   `<`) is never streamed. The caller decides what to say once the full
//!   text is known (see `dispatch::chat_with_tools_streaming`).
//! - Chat-template end markers (`<|im_end|>`, `<|endoftext|>`) and anything
//!   after them are dropped. A partial marker at the end of a chunk is held
//!   back until the next chunk shows what it is.

/// Characters that end a sentence when followed by whitespace.
const TERMINATORS: &[char] = &['.', '!', '?', '…', ';'];

/// Characters that may follow a terminator and still belong to the sentence
/// (closing quotes and brackets).
const CLOSERS: &[char] = &['"', '\'', '”', '’', '»', ')', ']'];

/// Markers the model emits at the end of its turn.
const END_MARKERS: &[&str] = &["<|im_end|>", "<|endoftext|>", "<|im_start|>"];

/// First characters of a reply that is not prose.
const NON_PROSE_START: &[char] = &['{', '[', '`', '<'];

/// Incremental sentence splitter. Feed chunks with [`SentenceSplitter::push`],
/// then call [`SentenceSplitter::finish`] once the reply is complete.
#[derive(Debug, Default)]
pub struct SentenceSplitter {
    buf: String,
    /// The reply looks like a tool call or markup: never emit anything.
    suppressed: bool,
    /// An end marker was seen: ignore everything after it.
    ended: bool,
    /// Whether anything was emitted yet.
    emitted: bool,
}

/// Split a complete text into sentences, so each one is synthesized (and
/// cached) on its own: a fixed opener such as "¡Mecachis!" then plays from
/// the phrase cache while the rest is synthesized. A text that is not prose
/// (the splitter suppresses it) comes back whole.
pub fn split_all(text: &str) -> Vec<String> {
    // "✓ ¡Mecachis! …": the silent acknowledgement in front is its own
    // clip (the confirmation chime).
    let ack = crate::tools::commands::SILENT_ACK;
    if let Some(rest) = text
        .trim_start()
        .strip_prefix(ack)
        .filter(|rest| rest.starts_with(char::is_whitespace))
    {
        let mut sentences = vec![ack.to_string()];
        sentences.extend(split_all(rest));
        return sentences;
    }
    let mut splitter = SentenceSplitter::new();
    let mut sentences = splitter.push(text);
    sentences.extend(splitter.finish());
    if sentences.is_empty() && !text.trim().is_empty() {
        sentences.push(text.trim().to_string());
    }
    sentences
}

impl SentenceSplitter {
    /// New, empty splitter.
    pub fn new() -> Self {
        Self::default()
    }

    /// Whether at least one sentence was returned.
    pub fn emitted(&self) -> bool {
        self.emitted
    }

    /// Append `chunk` and return the sentences completed by it.
    pub fn push(&mut self, chunk: &str) -> Vec<String> {
        if self.suppressed || self.ended {
            return Vec::new();
        }
        self.buf.push_str(chunk);

        if !self.emitted {
            if let Some(first) = self.buf.trim_start().chars().next() {
                if NON_PROSE_START.contains(&first) {
                    self.suppressed = true;
                    return Vec::new();
                }
            }
        }

        if let Some(at) = END_MARKERS.iter().filter_map(|m| self.buf.find(m)).min() {
            self.buf.truncate(at);
            self.ended = true;
        }

        // Only scan text that cannot be the start of an end marker.
        let scan_end = if self.ended {
            self.buf.len()
        } else {
            self.buf.rfind("<|").unwrap_or(self.buf.len())
        };

        let mut sentences = Vec::new();
        let mut start = 0;
        let scan = &self.buf[..scan_end];
        let mut chars = scan.char_indices().peekable();
        while let Some((i, c)) = chars.next() {
            let boundary_after = if c == '\n' {
                Some(i + c.len_utf8())
            } else if TERMINATORS.contains(&c) {
                // Absorb repeated terminators and closers ("?!", ".»").
                let mut end = i + c.len_utf8();
                while let Some(&(j, next)) = chars.peek() {
                    if TERMINATORS.contains(&next) || CLOSERS.contains(&next) {
                        end = j + next.len_utf8();
                        chars.next();
                    } else {
                        break;
                    }
                }
                // A terminator only ends a sentence once followed by
                // whitespace: "3.5" or a chunk that ends on "." might
                // continue.
                match chars.peek() {
                    Some(&(_, next)) if next.is_whitespace() => Some(end),
                    _ => None,
                }
            } else {
                None
            };
            if let Some(end) = boundary_after {
                let sentence = scan[start..end].trim();
                if !sentence.is_empty() {
                    sentences.push(sentence.to_string());
                }
                start = end;
            }
        }
        self.buf.drain(..start);
        if !sentences.is_empty() {
            self.emitted = true;
        }
        sentences
    }

    /// Return the last, unterminated sentence (if any) once the reply is
    /// complete. `None` when the reply was suppressed.
    pub fn finish(&mut self) -> Option<String> {
        if self.suppressed {
            return None;
        }
        if let Some(at) = END_MARKERS.iter().filter_map(|m| self.buf.find(m)).min() {
            self.buf.truncate(at);
        }
        let rest = std::mem::take(&mut self.buf);
        let rest = rest.trim();
        if rest.is_empty() {
            return None;
        }
        self.emitted = true;
        Some(rest.to_string())
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn split_all_separates_the_opener() {
        assert_eq!(
            super::split_all("¡Mecachis! «luz pasillo» no me ha contestado."),
            ["¡Mecachis!", "«luz pasillo» no me ha contestado."]
        );
        assert_eq!(super::split_all("✓"), ["✓"]);
        assert_eq!(
            super::split_all("✓ ¡Jopetas! No sé lo que es «nevera»."),
            ["✓", "¡Jopetas!", "No sé lo que es «nevera»."]
        );
        assert_eq!(super::split_all("{\"a\":1}"), ["{\"a\":1}"]);
        assert!(super::split_all("  ").is_empty());
    }

    use super::*;

    fn split_all(chunks: &[&str]) -> Vec<String> {
        let mut s = SentenceSplitter::new();
        let mut out: Vec<String> = chunks.iter().flat_map(|c| s.push(c)).collect();
        out.extend(s.finish());
        out
    }

    #[test]
    fn splits_on_terminators_followed_by_space() {
        assert_eq!(
            split_all(&["¡Claro! ¿Has visto ", "Sherlock? Es muy ", "bueno."]),
            vec!["¡Claro!", "¿Has visto Sherlock?", "Es muy bueno."]
        );
    }

    #[test]
    fn emits_a_sentence_as_soon_as_the_next_word_starts() {
        let mut s = SentenceSplitter::new();
        assert!(s.push("¡Hola").is_empty());
        assert!(s.push("!").is_empty(), "could still be '!?' or '!»'");
        assert_eq!(s.push(" Soy"), vec!["¡Hola!"]);
        assert_eq!(s.finish().as_deref(), Some("Soy"));
    }

    #[test]
    fn keeps_decimals_and_closers_together() {
        assert_eq!(
            split_all(&["Mide 3.5 metros. Dijo «hola.» Y se fue"]),
            vec!["Mide 3.5 metros.", "Dijo «hola.»", "Y se fue"]
        );
        assert_eq!(split_all(&["¿¡Qué?! Vale"]), vec!["¿¡Qué?!", "Vale"]);
    }

    #[test]
    fn drops_end_marker_even_when_split_across_chunks() {
        assert_eq!(
            split_all(&["Llena de trucos.<|im_", "end|>basura"]),
            vec!["Llena de trucos."]
        );
        assert_eq!(split_all(&["Hola.<|im_end|>"]), vec!["Hola."]);
    }

    #[test]
    fn suppresses_replies_that_look_like_tool_calls() {
        let mut s = SentenceSplitter::new();
        assert!(s.push(r#"{"name": "inform". "#).is_empty());
        assert!(s.push("Más texto. Y más.").is_empty());
        assert_eq!(s.finish(), None);
        assert!(!s.emitted());
        assert!(split_all(&["  ```json\n{}\n```"]).is_empty());
    }

    #[test]
    fn newline_ends_a_sentence() {
        assert_eq!(split_all(&["Uno\nDos"]), vec!["Uno", "Dos"]);
    }

    #[test]
    fn empty_and_whitespace_replies_emit_nothing() {
        assert!(split_all(&[]).is_empty());
        assert!(split_all(&["  ", "\n"]).is_empty());
    }

    #[test]
    fn multibyte_text_never_panics() {
        let out = split_all(&["¿Qué tal? ", "Muy bien… ", "¡Olé! 🎉"]);
        assert_eq!(out, vec!["¿Qué tal?", "Muy bien…", "¡Olé!", "🎉"]);
    }
}
