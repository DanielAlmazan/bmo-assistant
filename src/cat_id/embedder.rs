//! Client of the embedding worker (`scripts/cat_id_worker.py`).
//!
//! The worker loads DINOv2-small (ONNX, CPU) once and turns crop files into
//! L2-normalised vectors. It is started on first use and kept running; any
//! protocol error kills it, and the next call starts a fresh one. Calls are
//! blocking (run them in `spawn_blocking`) and serialised by a mutex.

use std::{
    io::{BufRead, BufReader, Read, Write},
    path::{Path, PathBuf},
    process::{Child, ChildStdin, ChildStdout, Command, Stdio},
    sync::Mutex,
};

use anyhow::{Context, bail};

/// Python with onnxruntime (`BMO_CAT_ID_PYTHON`).
pub const PYTHON_ENV: &str = "BMO_CAT_ID_PYTHON";
const DEFAULT_PYTHON: &str = "scripts/venv_catid/bin/python";
/// The ONNX model (`BMO_CAT_ID_MODEL`, also read by the worker).
pub const MODEL_ENV: &str = "BMO_CAT_ID_MODEL";
const DEFAULT_MODEL: &str = "models/cat-id/dinov2-small-int8.onnx";
const SCRIPT: &str = "scripts/cat_id_worker.py";
/// Longest line the worker may answer with (a batch of vectors).
const MAX_LINE_BYTES: usize = 4 * 1024 * 1024;

struct Worker {
    child: Child,
    stdin: ChildStdin,
    stdout: BufReader<ChildStdout>,
}

impl Drop for Worker {
    fn drop(&mut self) {
        if let Err(error) = self.child.kill() {
            tracing::debug!(%error, "cat id worker already gone");
        }
        if let Err(error) = self.child.wait() {
            tracing::warn!(%error, "could not reap the cat id worker");
        }
    }
}

/// Handle to the embedding worker.
pub struct Embedder {
    python: PathBuf,
    model: PathBuf,
    worker: Mutex<Option<Worker>>,
}

impl std::fmt::Debug for Embedder {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Embedder")
            .field("python", &self.python)
            .field("model", &self.model)
            .finish()
    }
}

impl Embedder {
    /// Paths from the environment, with the defaults of `download-models.sh catid`.
    pub fn from_env() -> Self {
        let var = |name: &str, default: &str| {
            std::env::var_os(name)
                .map(PathBuf::from)
                .unwrap_or_else(|| PathBuf::from(default))
        };
        Self {
            python: var(PYTHON_ENV, DEFAULT_PYTHON),
            model: var(MODEL_ENV, DEFAULT_MODEL),
            worker: Mutex::new(None),
        }
    }

    /// Whether the venv, the script and the model are installed.
    pub fn available(&self) -> bool {
        self.python.is_file() && self.model.is_file() && Path::new(SCRIPT).is_file()
    }

    fn start(&self) -> anyhow::Result<Worker> {
        let mut child = Command::new(&self.python)
            .arg("-I")
            .arg(SCRIPT)
            .env(MODEL_ENV, &self.model)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .spawn()
            .with_context(|| format!("start {}", self.python.display()))?;
        let stdin = child.stdin.take().context("worker stdin")?;
        let stdout = BufReader::new(child.stdout.take().context("worker stdout")?);
        let mut worker = Worker {
            child,
            stdin,
            stdout,
        };
        let ready = read_line(&mut worker.stdout)?;
        let ready: serde_json::Value = serde_json::from_str(&ready).context("worker greeting")?;
        if ready.get("ready").and_then(serde_json::Value::as_bool) != Some(true) {
            bail!("unexpected worker greeting: {ready}");
        }
        tracing::info!(dim = ?ready.get("dim"), "cat id worker ready");
        Ok(worker)
    }

    /// Start the worker now, so the first alert doesn't wait for the model.
    pub fn warm_up(&self) -> anyhow::Result<()> {
        self.embed(&[]).map(|_| ())
    }

    /// Embeddings of the images at `paths`, in order.
    pub fn embed(&self, paths: &[PathBuf]) -> anyhow::Result<Vec<Vec<f32>>> {
        let mut slot = self
            .worker
            .lock()
            .map_err(|_| anyhow::anyhow!("cat id worker lock poisoned"))?;
        if slot.is_none() {
            *slot = Some(self.start()?);
        }
        let worker = slot.as_mut().context("worker slot")?;
        let result = request(worker, paths);
        if result.is_err() {
            // Unknown state: the next call starts a fresh worker.
            *slot = None;
        }
        result
    }
}

fn read_line(stdout: &mut BufReader<ChildStdout>) -> anyhow::Result<String> {
    let mut line = String::new();
    let read = stdout
        .by_ref()
        .take(MAX_LINE_BYTES as u64)
        .read_line(&mut line)?;
    if read == 0 {
        bail!("cat id worker exited");
    }
    if !line.ends_with('\n') {
        bail!("cat id worker answer too long");
    }
    Ok(line)
}

fn request(worker: &mut Worker, paths: &[PathBuf]) -> anyhow::Result<Vec<Vec<f32>>> {
    let paths: Vec<String> = paths
        .iter()
        .map(|path| path.to_string_lossy().into_owned())
        .collect();
    let mut line = serde_json::to_string(&serde_json::json!({ "paths": paths }))?;
    line.push('\n');
    worker.stdin.write_all(line.as_bytes())?;
    worker.stdin.flush()?;
    let reply: serde_json::Value = serde_json::from_str(&read_line(&mut worker.stdout)?)?;
    if let Some(error) = reply.get("error") {
        bail!("cat id worker: {error}");
    }
    let vectors: Vec<Vec<f32>> =
        serde_json::from_value(reply.get("embeddings").cloned().unwrap_or_default())?;
    if vectors.len() != paths.len() {
        bail!(
            "cat id worker returned {} vectors for {} images",
            vectors.len(),
            paths.len()
        );
    }
    Ok(vectors)
}
