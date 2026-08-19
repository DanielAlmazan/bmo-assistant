//! Quick test of the local LLM via the `tools/llama-cli` subprocess.
//!
//! Usage:
//!   cargo run --example test_llm --features llama -- "Tell me a joke"
//!
//! Configured by the same env vars as the production engine:
//!   `LLAMA_BIN` (default: `/home/bmo/bmo-ai/tools/llama-cli`)
//!   `LLM_MODEL` (default: `/home/bmo/bmo-ai/models/qwen2.5-1.5b-q4km.gguf`)

use std::process::{Command, Stdio};

fn main() -> anyhow::Result<()> {
    let model = std::env::var("LLM_MODEL")
        .unwrap_or_else(|_| "/home/bmo/bmo-ai/models/qwen2.5-1.5b-q4km.gguf".to_string());
    let binary = std::env::var("LLAMA_BIN")
        .unwrap_or_else(|_| "/home/bmo/bmo-ai/tools/llama-cli".to_string());
    let prompt = std::env::args().nth(1).unwrap_or_else(|| {
        "Conversación:\n- Humano: ¿Cuál es la capital de Francia?\n- Tú:".to_string()
    });

    println!("→ {model}");
    println!("! {binary}");
    println!("? {prompt}\n");

    let out = Command::new(&binary)
        .args([
            "-m",
            &model,
            "-n",
            "64",
            "-t",
            "4",
            "--temp",
            "0.7",
            "-c",
            "512",
            "-ngl",
            "0",
            "-no-cnv",
            "--no-display-prompt",
            "-p",
            &prompt,
        ])
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit())
        .output()?;

    if !out.status.success() {
        anyhow::bail!("llama-cli exited {}", out.status);
    }
    print!("{}", String::from_utf8_lossy(&out.stdout));
    Ok(())
}
