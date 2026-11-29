#!/usr/bin/env python3
"""Cat identifier worker: turns cat crops into DINOv2 embeddings.

BMO (src/cat_id/embedder.rs) starts it once and keeps it running. Protocol,
one JSON object per line:

    stdin:  {"paths": ["data/cat-id/sightings/<id>/cat-0.jpg", ...]}
    stdout: {"embeddings": [[384 floats], ...]}   (L2-normalised)
       or:  {"error": "..."}

The first line on stdout is {"ready": true, "dim": N} once the model is
loaded. Env: BMO_CAT_ID_MODEL (default models/cat-id/dinov2-small-int8.onnx).
"""

import json
import os
import sys

import numpy as np
import onnxruntime as ort
from PIL import Image

MEAN = np.array([0.485, 0.456, 0.406], dtype=np.float32)
STD = np.array([0.229, 0.224, 0.225], dtype=np.float32)
SIZE = 224


def load(path):
    image = Image.open(path).convert("RGB")
    if image.size != (SIZE, SIZE):
        image = image.resize((SIZE, SIZE), Image.BICUBIC)
    pixels = (np.asarray(image, dtype=np.float32) / 255.0 - MEAN) / STD
    return pixels.transpose(2, 0, 1)


def main():
    model = os.environ.get("BMO_CAT_ID_MODEL", "models/cat-id/dinov2-small-int8.onnx")
    options = ort.SessionOptions()
    options.intra_op_num_threads = 2
    session = ort.InferenceSession(model, options, providers=["CPUExecutionProvider"])
    input_name = session.get_inputs()[0].name
    outputs = [o.name for o in session.get_outputs()]
    pooled = "pooler_output" if "pooler_output" in outputs else None

    def embed(batch):
        result = session.run([pooled] if pooled else None, {input_name: batch})
        vectors = result[0] if pooled else result[0][:, 0, :]
        norms = np.linalg.norm(vectors, axis=1, keepdims=True)
        return vectors / np.maximum(norms, 1e-12)

    dim = embed(np.zeros((1, 3, SIZE, SIZE), dtype=np.float32)).shape[1]
    print(json.dumps({"ready": True, "dim": int(dim)}), flush=True)

    for line in sys.stdin:
        try:
            paths = json.loads(line)["paths"]
            if not paths:
                reply = {"embeddings": []}
            else:
                batch = np.stack([load(p) for p in paths]).astype(np.float32)
                reply = {"embeddings": [[round(float(x), 6) for x in v] for v in embed(batch)]}
        except Exception as error:  # noqa: BLE001 — every failure goes back to BMO
            reply = {"error": f"{type(error).__name__}: {error}"}
        print(json.dumps(reply), flush=True)


if __name__ == "__main__":
    main()
