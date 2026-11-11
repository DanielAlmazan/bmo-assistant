//! Telegram bot — split per SOLID/Clean Architecture:
//!
//! | submodule   | responsibility                                            |
//! |-------------|-----------------------------------------------------------|
//! | `access`    | allowlist enforcement (pure)                              |
//! | `commands`  | "enciende X" / "apaga X" parsing + matching (pure async) |
//! | `settings_menu` | `/ajustes`, `/horario`, `/intervalo` parsing + buttons (pure) |
//! | `transcribe`| voice/audio → text download, ffmpeg + whisper pipeline   |
//! | `bot`       | long-polling loop + per-message orchestration            |

pub mod access;
#[cfg(feature = "hailo-vision")]
pub mod alerts;
pub mod commands;
mod media;
pub mod settings_menu;
mod transcribe;

pub mod bot;

pub use bot::TelegramBot;
