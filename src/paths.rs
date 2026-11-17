//! Default locations of the external binaries and models.
//!
//! Every path is relative to the project folder, which is the working
//! directory of `bmo-ai.service` (like `data/` and `web/`), so the project
//! can live anywhere. Each one can be overridden with the environment
//! variable named in its doc comment, usually from `.env`.

/// Whisper GGML model (`WHISPER_MODEL`).
pub const WHISPER_MODEL: &str = "models/ggml-small.bin";

/// Hailo LLM model (`HAILO_LLM_HEF`).
#[cfg(feature = "hailo-llm")]
pub const HAILO_LLM_HEF: &str = "models/hailo/Qwen2-1.5B-Instruct-Function-Calling-v1.hef";

/// C++ bridge that runs the Hailo LLM (`HAILO_BMO_BRIDGE`).
#[cfg(feature = "hailo-llm")]
pub const HAILO_BRIDGE: &str = "tools/hailo-bmo-bridge/build/hailo_bmo_bridge";

/// llama.cpp CLI used by the CPU LLM (`LLAMA_BIN`) and the FunctionGemma
/// router (`FUNCTIONGEMMA_BIN`).
pub const LLAMA_CLI: &str = "tools/llama-cli";

/// FunctionGemma router model (`FUNCTIONGEMMA_MODEL`).
pub const FUNCTIONGEMMA_MODEL: &str = "models/functiongemma/functiongemma-270m-it-q8_0.gguf";

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    #[test]
    fn defaults_are_relative_to_the_project() {
        let mut all = vec![WHISPER_MODEL, LLAMA_CLI, FUNCTIONGEMMA_MODEL];
        #[cfg(feature = "hailo-llm")]
        all.extend([HAILO_LLM_HEF, HAILO_BRIDGE]);
        for p in all {
            assert!(Path::new(p).is_relative(), "{p} must be relative");
        }
    }
}
