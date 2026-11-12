// tools/hailo-bmo-bridge/hailo_bmo_bridge.cpp
//
// Production shim that wraps `libhailort-genai`'s LLM API for BMO.
//
// Purpose
// -------
// BMO's main process is Rust and the rest of its ML stack already
// shells out to `llama-cli` over stdin/stdout. We mirror that pattern
// here so adding Hailo inference costs us zero FFI: just another
// subprocess to manage. This binary is the subprocess.
//
// Protocol (length-prefixed binary over stdin/stdout)
// ---------------------------------------------------
// Each message starts with a single-byte `msg_type` discriminator:
//
//   type = 0 (legacy text)
//     [4 bytes BE uint32: N] [1 byte msg_type=0] [N bytes UTF-8]
//     The payload is a raw text prompt that the shim passes through
//     `generator->write(std::string)` unchanged. BMO used this mode
//     historically (pre-July 2026) to ship ChatML strings.
//
//   type = 1 (Hailo-native structured)
//     [4 bytes BE uint32: N] [1 byte msg_type=1] [payload of N bytes]
//     The payload itself is itself length-prefixed:
//
//       [4 bytes BE uint32: N_ms][for each i: [4 bytes BE uint32 len][len bytes json_i]][4 bytes BE uint32: N_tools][for each j: [4 bytes BE uint32 len][len bytes tool_j]]
//
//     - `N_ms` is the number of role/content JSON dicts (system +
//       alternating user/assistant + optional tool-result blocks).
//       Each `json_i` looks like
//         `{"role": "system", "content": "..."}` or
//         `{"role": "user",   "content": "..."}` or
//         `{"role": "assistant", "content": "..."}` or
//         `{"role": "tool", "content": "..."}`.
//     - `N_tools` is the number of tool definitions; `tool_j` looks
//       like
//         `{"name": "tool_name", "description": "...", "parameters": {...}}`.
//
//     The shim forwards the structured input to
//     `generator->write(json_msgs, tools_json_strings)`. Hailo's LLM
//     runtime applies the model's chat template internally; for
//     Qwen2-1.5B-Instruct-Function-Calling-v1 this registers the tool
//     definitions so the model emits the correct `tool_call` XML block.
//
//   type = 2 (structured, streamed reply)
//     Same payload as type 1. The reply is streamed instead: one
//     length-prefixed frame per generated chunk as soon as the model
//     produces it, then a zero-length frame to end it. Chunks are raw
//     token text and may split a multi-byte UTF-8 character.
//
// On stdout, for types 0 and 1 the shim writes the model's full response
// as one length-prefixed frame followed by an immediate flush, then loops.
// If generation fails it writes the error frame 0xFFFFFFFF instead (for
// type 2 that frame also ends the stream). On EOF on stdin (or
// SIGTERM/SIGINT), the shim cleans up VDevice + LLM and exits with status 0.
//
// stderr is reserved for human-readable logs.
//
// Usage
// -----
//   hailo_bmo_bridge <hef_path>
//
// Env vars (optional, with defaults):
//   HAILO_BMO_MAX_TOKENS   default 128
//   HAILO_BMO_TEMPERATURE  default 0.7
//   HAILO_BMO_TOP_P        default 0.9
//   HAILO_BMO_TOP_K        default 40
//
// Why these choices
// -----------------
//   * Length-prefixed beats line-based because prompts contain
//     newlines (system message + user message + assistant turn).
//   * The shim holds the HEF loaded for the entire process lifetime.
//     Setup cost (≈5 s on Hailo-10H) is paid once per BMO restart.
//   * We don't load the prompt template here. BMO already wraps
//     every prompt in ChatML before sending; the shim passes it
//     through as-is. That keeps the shim a thin adapter and lets
//     us swap templates without recompiling.
//   * No FFI into Rust. The boundary is a clean subprocess with a
//     binary protocol. If Hailo breaks ABI tomorrow, only this
//     file changes.

#include <hailo/genai/llm/llm.hpp>
#include <hailo/vdevice.hpp>

#include <atomic>
#include <chrono>
#include <csignal>
#include <cstdint>
#include <cstdlib>
#include <cstring>
#include <iostream>
#include <optional>
#include <string>
#include <vector>

namespace g = hailort::genai;

// ---------- Length-prefixed I/O ----------

static bool write_u32_be(std::ostream &out, uint32_t v)
{
    char buf[4];
    buf[0] = (char)((v >> 24) & 0xff);
    buf[1] = (char)((v >> 16) & 0xff);
    buf[2] = (char)((v >>  8) & 0xff);
    buf[3] = (char)((v      ) & 0xff);
    out.write(buf, 4);
    return out.good();
}

static bool write_msg(std::ostream &out, const std::string &payload)
{
    if (!write_u32_be(out, static_cast<uint32_t>(payload.size())))
        return false;
    out.write(payload.data(), static_cast<std::streamsize>(payload.size()));
    out.flush();
    return out.good();
}

// Frame written instead of a reply (or to end a stream) when generation
// fails, so the parent never blocks waiting for a reply that will not come.
// The Rust side caps real frames at 4 MiB, so this value is unambiguous.
static constexpr uint32_t kErrorFrame = 0xFFFFFFFFu;

static bool write_error_frame(std::ostream &out)
{
    bool ok = write_u32_be(out, kErrorFrame);
    out.flush();
    return ok && out.good();
}

// Read exactly N bytes from a streambuf. Returns false on EOF/error.
static bool read_exact(std::istream &in, char *dst, std::size_t n)
{
    in.read(dst, static_cast<std::streamsize>(n));
    if (in.gcount() != static_cast<std::streamsize>(n))
        return false;
    return true;
}

static bool read_u32_be(std::istream &in, uint32_t &out_v)
{
    char buf[4];
    if (!read_exact(in, buf, 4)) return false;
    out_v = (static_cast<uint8_t>(buf[0]) << 24) |
            (static_cast<uint8_t>(buf[1]) << 16) |
            (static_cast<uint8_t>(buf[2]) <<  8) |
            (static_cast<uint8_t>(buf[3])      );
    return true;
}

// Bound to keep a malformed prompt from OOM-ing us. 1 MiB is generous
// for any LLM prompt and well under typical OS pipe buffer limits.
static constexpr std::size_t kMaxPromptBytes = 1u << 20;


// Read one length-prefixed string. Returns false on EOF/error or
// when the length exceeds kMaxPromptBytes (same bound as read_msg).
static bool read_one_string(std::istream &in, std::string &out_str)
{
    uint32_t len = 0;
    if (!read_u32_be(in, len)) return false;
    if (len > kMaxPromptBytes) {
        std::cerr << "[hailo-bmo-bridge] structured payload string too large: "
                  << len << " bytes (max " << kMaxPromptBytes << ")\n";
        return false;
    }
    if (len == 0) {
        out_str.clear();
        return true;
    }
    out_str.assign(len, '\0');
    return read_exact(in, out_str.data(), len);
}

// Read N length-prefixed strings (N is uint32 BE). Useful for the
// structured JSON message batch where the parent packs
// (system+user+assistant+tool) into one wire payload.
static bool read_n_strings(std::istream &in, std::vector<std::string> &out)
{
    uint32_t n = 0;
    if (!read_u32_be(in, n)) return false;
    out.clear();
    out.reserve(n);
    for (uint32_t i = 0; i < n; ++i) {
        std::string s;
        if (!read_one_string(in, s)) return false;
        out.push_back(std::move(s));
    }
    return true;
}

// ---------- SIGTERM handling ----------

static std::atomic<bool> g_should_exit{false};
static void handle_signal(int) { g_should_exit.store(true); }

// ---------- Generation parameters ----------

struct GenConfig {
    uint32_t max_tokens;
    float    temperature;
    float    top_p;
    uint32_t top_k;
    bool     rebuild_per_turn;
};

static GenConfig load_config()
{
    auto env_u32 = [](const char *name, uint32_t def) {
        const char *v = std::getenv(name);
        if (!v || !*v) return def;
        return static_cast<uint32_t>(std::strtoul(v, nullptr, 10));
    };
    auto env_f = [](const char *name, float def) {
        const char *v = std::getenv(name);
        if (!v || !*v) return def;
        return static_cast<float>(std::atof(v));
    };
    auto env_bool = [](const char *name, bool def) {
        const char *v = std::getenv(name);
        if (!v || !*v) return def;
        return !(std::strcmp(v, "0") == 0 ||
                 std::strcmp(v, "false") == 0 ||
                 std::strcmp(v, "FALSE") == 0 ||
                 std::strcmp(v, "no")    == 0);
    };
    return {
        env_u32 ("HAILO_BMO_MAX_TOKENS",        128u),
        env_f   ("HAILO_BMO_TEMPERATURE",       0.7f),
        env_f   ("HAILO_BMO_TOP_P",             0.9f),
        env_u32 ("HAILO_BMO_TOP_K",             40u),
        env_bool("HAILO_BMO_REBUILD_PER_TURN",  false),
    };
}

// ---------- Main loop ----------

int main(int argc, char **argv)
{
    if (argc < 2) {
        std::cerr << "usage: " << argv[0] << " <hef_path>\n";
        return 2;
    }
    const std::string hef = argv[1];

    // Install signal handlers so systemctl stop / kill -TERM clean
    // up the VDevice and LLM resources. SA_RESTART keeps stdin reads
    // alive after a signal.
    struct sigaction sa {};
    sa.sa_handler = handle_signal;
    sigemptyset(&sa.sa_mask);
    sa.sa_flags = SA_RESTART;
    sigaction(SIGTERM, &sa, nullptr);
    sigaction(SIGINT,  &sa, nullptr);

    const GenConfig cfg = load_config();
    std::cerr << "[hailo-bmo-bridge] starting; hef=" << hef
              << " max_tokens=" << cfg.max_tokens
              << " temp="        << cfg.temperature
              << " top_p="       << cfg.top_p
              << " top_k="       << cfg.top_k
              << " rebuild_per_turn=" << (cfg.rebuild_per_turn ? "true" : "false")
              << "\n";

    // ---- 1. Boot VDevice + LLM ----
    // Join a named VDevice group so the Hailo-10H is shared with the
    // vision pipeline (hailonet `vdevice-group-id`) in another process.
    // The default group id ("UNIQUE") takes the device exclusively and
    // fails with HAILO_OUT_OF_PHYSICAL_DEVICES while vision is running.
    // Hailo-10H shares across processes without the HailoRT service.
    const char *group_env = std::getenv("HAILO_BMO_VDEVICE_GROUP");
    const std::string group_id = (group_env && *group_env) ? group_env : "SHARED";
    hailo_vdevice_params_t vdevice_params {};
    if (hailo_init_vdevice_params(&vdevice_params) != HAILO_SUCCESS) {
        std::cerr << "[hailo-bmo-bridge] hailo_init_vdevice_params failed\n";
        return 1;
    }
    vdevice_params.group_id = group_id.c_str();
    vdevice_params.scheduling_algorithm = HAILO_SCHEDULING_ALGORITHM_ROUND_ROBIN;
    std::cerr << "[hailo-bmo-bridge] vdevice group=" << group_id << "\n";
    auto vdevice_exp = hailort::VDevice::create_shared(vdevice_params);
    if (!vdevice_exp) {
        std::cerr << "[hailo-bmo-bridge] VDevice::create_shared failed: "
                  << vdevice_exp.status() << "\n";
        return 1;
    }
    auto vdevice = vdevice_exp.value();

    g::LLMParams llm_params(hef);
    auto llm_exp = g::LLM::create(vdevice, llm_params);
    if (!llm_exp) {
        std::cerr << "[hailo-bmo-bridge] LLM::create failed: "
                  << llm_exp.status() << "\n";
        return 1;
    }
    auto llm = std::move(llm_exp.value());

    // ---- 2. Build default generator params once. Per-call params
    // would force us to re-create the generator each time, which
    // is a 5 s warm-up; defaults are stable enough for BMO. ----
    auto params_exp = llm.create_generator_params();
    if (!params_exp) {
        std::cerr << "[hailo-bmo-bridge] create_generator_params failed: "
                  << params_exp.status() << "\n";
        return 1;
    }
    auto &params = params_exp.value();
    params.set_max_generated_tokens(cfg.max_tokens);
    params.set_temperature(cfg.temperature);
    params.set_do_sample(true);
    params.set_top_p(cfg.top_p);
    params.set_top_k(cfg.top_k);

    // One persistent generator for the whole process lifetime. The
    // Hailo API requires only one generator at a time, so we
    // serialize requests with a mutex at the OS level (subprocess
    // model: BMO's parent already serializes requests via the
    // engine's own mutex).
    auto gen_exp = llm.create_generator(params);
    if (!gen_exp) {
        std::cerr << "[hailo-bmo-bridge] create_generator failed: "
                  << gen_exp.status() << "\n";
        return 1;
    }
    std::optional<g::LLMGenerator> generator =
        std::move(gen_exp.value());

    std::cerr << "[hailo-bmo-bridge] ready\n";

    // ---- 3. Main loop: read prompt, generate, write response ----
    std::cin.tie(nullptr);
    while (!g_should_exit.load()) {
        // 4-byte length prefix (existing protocol header).
        uint32_t total_len = 0;
        if (!read_u32_be(std::cin, total_len)) {
            break;  // EOF — parent closed the pipe.
        }
        if (total_len == 0 || total_len > kMaxPromptBytes) {
            std::cerr << "[hailo-bmo-bridge] request envelope too large: "
                      << total_len << " bytes (max " << kMaxPromptBytes << ")\n";
            break;
        }
        // Read the envelope body so we can peek the msg_type byte.
        std::string envelope;
        envelope.assign(total_len, '\0');
        if (total_len > 0 && !read_exact(std::cin, envelope.data(), total_len)) break;
        if (envelope.empty()) {
            std::cerr << "[hailo-bmo-bridge] empty envelope\n";
            continue;
        }
        const uint8_t msg_type = static_cast<uint8_t>(envelope[0]);
        const char *body = envelope.data() + 1;
        const std::size_t body_len = envelope.size() - 1;

        // Lightweight cursor over the envelope body. We wrap std::string
        // by piping into a stringstream so we can reuse `read_*` helpers
        // uniformly without bringing in a real buffer type.
        std::stringstream body_stream;
        body_stream.write(body, static_cast<std::streamsize>(body_len));
        body_stream.tie(nullptr);

        std::vector<std::string> json_msgs;
        std::vector<std::string> tools_json;
        std::string prompt;

        if (msg_type == 0) {
            // Legacy text path. Whole envelope body is the ChatML prompt.
            prompt.assign(body, body_len);
        } else if (msg_type == 1 || msg_type == 2) {
            // Structured path. Two length-prefixed batches: messages, tools.
            // msg_type 2 has the same body but streams the reply: one frame
            // per generated chunk, then a zero-length frame.
            if (!read_n_strings(body_stream, json_msgs)) {
                std::cerr << "[hailo-bmo-bridge] failed to read structured "
                          << "messages from envelope\n";
                break;
            }
            if (!read_n_strings(body_stream, tools_json)) {
                std::cerr << "[hailo-bmo-bridge] failed to read structured "
                          << "tools from envelope\n";
                break;
            }
            std::cerr << "[hailo-bmo-bridge] structured request: "
                      << json_msgs.size() << " msgs, "
                      << tools_json.size() << " tools"
                      << (msg_type == 2 ? ", streaming" : "") << "\n";
        } else {
            std::cerr << "[hailo-bmo-bridge] unknown msg_type="
                      << static_cast<unsigned>(msg_type)
                      << "; expected 0 (text), 1 (structured) or 2 (streamed)\n";
            if (!write_error_frame(std::cout)) break;
            continue;
        }
        // Reusable: drop unused std::string prompt = ... after we extract
        // msg_type==1 below. Keeping the `prompt` variable lets the rest
        // of the loop stay unchanged below this block.

        const bool streaming = (msg_type == 2);
        auto t_turn_start = std::chrono::steady_clock::now();

        // The Hailo API used to insist on only one generator at a time
        // and lifetime-of-one-generation, but `clear_context` + `write`
        // + `generate` on the same instance works reliably on
        // `Qwen2-1.5B-Instruct-Function-Calling-v1` HEF (validated
        // 2026-07-09, see `HAILO_BMO_REBUILD_PER_TURN` below). We keep
        // `params` stable across calls and re-use the generator.
        //
        // Before each write we also call `LLM::clear_context()` to
        // wipe the Hailo LLM's internal KV cache. The chat history
        // is already baked into the prompt we send, so the LLM
        // doesn't need its own rolling context — and without this
        // reset HailoRT emits
        //   [warning] Conversation context is full. It is
        //   adivsable to clear context as cache size was reached
        // after a few turns, after which the model produces
        // garbage (observed in production 2026-07-08). Clearing
        // before each request costs essentially nothing (it's a
        // device-side op, no reload) and keeps the LLM stateless
        // from BMO's perspective, which is exactly what we want
        // since BMO manages history itself.
        auto clear_status = llm.clear_context();
        if (clear_status != HAILO_SUCCESS) {
            std::cerr << "[hailo-bmo-bridge] clear_context failed: "
                      << clear_status << " (continuing anyway)\n";
        }
        auto t_after_clear = std::chrono::steady_clock::now();

        hailo_status write_status = HAILO_SUCCESS;
        if (msg_type == 0) {
            write_status = generator->write(prompt);
        } else {
            // msg_type == 1: structured JSON prompts with tool definitions.
            // Empty tools vector is allowed — the model just won't emit
            // tool calls — but BMO always sends at least one tool when
            // LLM_ENGINE=hailo, so the empty case is rarely exercised.
            write_status = generator->write(json_msgs, tools_json);
        }
        auto t_after_write = std::chrono::steady_clock::now();
        if (write_status != HAILO_SUCCESS) {
            std::cerr << "[hailo-bmo-bridge] generator.write failed: "
                      << write_status << "\n";
            if (!write_error_frame(std::cout)) break;
            // Try to recover by rebuilding the generator on the next
            // iteration. Bail out of this one.
            generator.reset();
            auto fresh = llm.create_generator(params);
            if (!fresh) break;
            generator.emplace(std::move(fresh.value()));
            continue;
        }

        auto comp_exp = generator->generate();
        auto t_after_generate_call = std::chrono::steady_clock::now();
        if (!comp_exp) {
            std::cerr << "[hailo-bmo-bridge] generate failed: "
                      << comp_exp.status() << "\n";
            if (!write_error_frame(std::cout)) break;
            generator.reset();
            auto fresh = llm.create_generator(params);
            if (!fresh) break;
            generator.emplace(std::move(fresh.value()));
            continue;
        }
        auto completion = std::move(comp_exp.value());

        std::string response;
        bool stream_ok = true;
        std::optional<std::chrono::steady_clock::time_point> t_first_chunk;
        // Forward one generated chunk: streamed requests get it right away
        // (BMO starts speaking after the first sentence), and every request
        // keeps the full text for the trace and the non-streamed reply.
        // Empty chunks are skipped because a zero-length frame ends a stream.
        auto on_chunk = [&](const std::string &chunk) {
            if (chunk.empty()) return;
            if (!t_first_chunk) t_first_chunk = std::chrono::steady_clock::now();
            response += chunk;
            if (streaming && stream_ok && !write_msg(std::cout, chunk)) {
                stream_ok = false;
            }
        };
        // Pull tokens until the model signals end-of-generation.
        while (completion.generation_status() ==
               g::LLMGeneratorCompletion::Status::GENERATING) {
            auto next = completion.read();
            if (!next) break;
            on_chunk(next.value());
        }
        // One last read in case the loop above exited before the
        // final token landed (status can flip between the read and
        // the loop check).
        if (completion.generation_status() ==
            g::LLMGeneratorCompletion::Status::GENERATING) {
            auto next = completion.read();
            if (next) on_chunk(next.value());
        }
        auto t_after_decode = std::chrono::steady_clock::now();

        // Per-call timing breakdown (stderr — disabled by default,
        // enable with HAILO_BMO_TRACE=1).
        if (std::getenv("HAILO_BMO_TRACE")) {
            auto ms = [](auto a, auto b) {
                return std::chrono::duration_cast<std::chrono::milliseconds>(b - a).count();
            };
            std::cerr << "[hailo-bmo-bridge] trace turn: clear=" << ms(t_turn_start, t_after_clear)
                      << " write="     << ms(t_after_clear,  t_after_write)
                      << " gen_call="  << ms(t_after_write,  t_after_generate_call)
                      << " first_chunk=" << (t_first_chunk ? ms(t_after_generate_call, *t_first_chunk) : -1)
                      << " decode="    << ms(t_after_generate_call, t_after_decode)
                      << " total="     << ms(t_turn_start,   t_after_decode)
                      << " resp_bytes=" << response.size() << "\n";
        }
        (void)t_after_clear; (void)t_after_write; (void)t_after_generate_call; (void)t_after_decode;

        // Streamed replies end with a zero-length frame; the others are
        // one frame with the whole text.
        const bool wrote = streaming ? (stream_ok && write_msg(std::cout, std::string()))
                                     : write_msg(std::cout, response);
        if (!wrote) {
            std::cerr << "[hailo-bmo-bridge] stdout write failed; exiting\n";
            break;
        }

        // Per-turn generator lifecycle.
        //
        // Default (HAILO_BMO_REBUILD_PER_TURN=0, false):
        //     Reuse the same LLMGenerator across requests. The next
        //     iteration's `clear_context()` wipes the LLM's internal
        //     KV cache, and `generator->write()` rewrites the next
        //     prompt — same instance, fresh state. This avoids the
        //     ~3-5 s LLMGenerator warm-up we used to pay per BMO
        //     turn (saw 7+ s per turn in baseline benchmark on
        //     2026-07-09 before this flag landed).
        //
        // Legacy / fallback (HAILO_BMO_REBUILD_PER_TURN=1, true):
        //     Destroy + recreate the generator per turn. Useful as
        //     a safety net if reuse starts producing unexpected
        //     outputs (e.g. a future HEF that doesn't tolerate
        //     reuse). We keep the fallback intact so we can flip
        //     back instantly via env var without recompiling.
        if (cfg.rebuild_per_turn) {
            generator.reset();
            auto fresh = llm.create_generator(params);
            if (!fresh) {
                std::cerr << "[hailo-bmo-bridge] generator rebuild failed; "
                          << "shutting down\n";
                break;
            }
            generator.emplace(std::move(fresh.value()));
        }
        // Else: leave the generator alive. The next loop iteration
        // calls `clear_context()` + `write()` + `generate()` on it
        // directly.
    }

    if (g_should_exit.load()) {
        std::cerr << "[hailo-bmo-bridge] signal received; exiting\n";
    } else {
        std::cerr << "[hailo-bmo-bridge] stdin EOF; exiting\n";
    }
    return 0;
}