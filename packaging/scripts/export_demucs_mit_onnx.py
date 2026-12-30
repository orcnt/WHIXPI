#!/usr/bin/env python3
"""Export Meta's MIT-licensed Demucs v4 (`htdemucs`) weights to a clean single-file ONNX artifact.

Generates:
  - A verified standalone ONNX file (default: `dist/demucs-v4-mit/htdemucs.onnx`)
  - SHA-256 digest and exact byte size
  - A ready-to-paste `crates/whixpi-models/src/catalog.rs` snippet

License chain:
  - Source code & weights: `facebookresearch/demucs` (MIT License)
  - Output artifact: MIT-compatible, pinned by immutable release URL + SHA-256

Usage:
  python export_demucs_mit_onnx.py --dry-run
  python export_demucs_mit_onnx.py --output dist/demucs-v4-mit/htdemucs.onnx --verify-ort
"""

from __future__ import annotations

import argparse
import hashlib
import json
import sys
from dataclasses import asdict, dataclass
from pathlib import Path
from typing import Any

PENDING_SHA256 = "0" * 64
ALLOWED_MIT_MODELS = ("htdemucs", "htdemucs_ft", "htdemucs_6s", "hdemucs_mmi")
DEFAULT_MODEL = "htdemucs"
DEFAULT_SAMPLE_RATE = 44_100
DEFAULT_SEGMENT_SECONDS = 7.8
DEFAULT_SEGMENT_SAMPLES = int(round(DEFAULT_SAMPLE_RATE * DEFAULT_SEGMENT_SECONDS))  # 343980
DEFAULT_OPSET = 17
DEFAULT_REPO = "orcnt/WHIXPI"
DEFAULT_RELEASE_TAG = "models-demucs-v4-mit-v1"
DEFAULT_OUTPUT = Path("dist/demucs-v4-mit/htdemucs.onnx")
HASH_CHUNK_BYTES = 4 * 1024 * 1024  # 4 MiB


@dataclass(frozen=True)
class ExportPlan:
    model_name: str
    license_id: str
    upstream_repo: str
    output_path: str
    output_mode: str
    sample_rate_hz: int
    segment_samples: int
    segment_seconds: float
    opset_version: int
    input_name: str
    input_shape: list[int]
    output_name: str
    output_shape: list[int]
    release_url: str
    expected_single_file: bool
    verify_ort: bool
    min_free_vram_mb: int
    whixpi_16k_chunk_samples: int
    whixpi_16k_overlap_samples: int
    whixpi_16k_overlap_ratio: float


def compute_sha256_streaming(file_path: Path) -> str:
    """Compute SHA-256 hex digest without loading the entire model into RAM."""
    digest = hashlib.sha256()
    with file_path.open("rb") as handle:
        while True:
            block = handle.read(HASH_CHUNK_BYTES)
            if not block:
                break
            digest.update(block)
    return digest.hexdigest()


def build_release_url(repo: str, release_tag: str, filename: str) -> str:
    clean_repo = repo.strip().strip("/")
    clean_tag = release_tag.strip().strip("/")
    return f"https://github.com/{clean_repo}/releases/download/{clean_tag}/{filename}"


def build_catalog_snippet(
    *,
    filename: str,
    release_url: str,
    byte_size: int,
    sha256_hex: str,
    min_free_vram_mb: int = 3072,
) -> str:
    """Render an exact `ModelCatalogEntry` snippet matching `crates/whixpi-models/src/catalog.rs`."""
    sha_expr = (
        "PENDING_SHA256.to_string()"
        if sha256_hex == PENDING_SHA256
        else f'"{sha256_hex}".to_string()'
    )
    bytes_comment = (
        " // pending_pin: run export without --dry-run (~288.9 MiB est.)"
        if byte_size == 0
        else ""
    )
    return (
        "        // 5. Demucs v4 htdemucs (MIT ONNX) — MIT (Green), clean export from official Meta MIT repo.\n"
        "        ModelCatalogEntry {\n"
        '            id: "demucs-v4-mit".to_string(),\n'
        '            display_name: "Demucs v4 htdemucs (MIT ONNX)".to_string(),\n'
        '            kind: "vocal".to_string(),\n'
        '            license_id: "MIT".to_string(),\n'
        "            badge: LicenseBadge::Green,\n"
        f"            min_free_vram_mb: {min_free_vram_mb},\n"
        "            files: vec![ModelFileSpec {\n"
        f'                relative_path: "{filename}".to_string(),\n'
        f'                url: "{release_url}".to_string(),\n'
        f"                bytes: {byte_size},{bytes_comment}\n"
        f"                sha256: {sha_expr},\n"
        "            }],\n"
        "        },"
    )


def build_export_plan(args: argparse.Namespace) -> ExportPlan:
    output_path = Path(args.output)
    filename = output_path.name
    num_stems = 6 if args.model == "htdemucs_6s" else 4
    output_shape = (
        [1, 2, args.segment_samples]
        if args.output_mode == "vocals"
        else [1, num_stems, 2, args.segment_samples]
    )
    output_name = "vocals" if args.output_mode == "vocals" else "stems"
    return ExportPlan(
        model_name=args.model,
        license_id="MIT",
        upstream_repo="https://github.com/facebookresearch/demucs",
        output_path=str(output_path),
        output_mode=args.output_mode,
        sample_rate_hz=args.sample_rate,
        segment_samples=args.segment_samples,
        segment_seconds=round(args.segment_samples / float(args.sample_rate), 3),
        opset_version=args.opset,
        input_name="mix",
        input_shape=[1, 2, args.segment_samples],
        output_name=output_name,
        output_shape=output_shape,
        release_url=build_release_url(args.repo, args.release_tag, filename),
        expected_single_file=True,
        verify_ort=bool(args.verify_ort),
        min_free_vram_mb=3072,
        whixpi_16k_chunk_samples=124_800,
        whixpi_16k_overlap_samples=31_200,
        whixpi_16k_overlap_ratio=0.25,
    )


def verify_single_file_output(output_path: Path) -> None:
    """Fail if ONNX exporter emitted external weight sidecars (`.data` / `_data`)."""
    sidecars = [
        p
        for p in output_path.parent.iterdir()
        if p != output_path
        and p.is_file()
        and (p.name.startswith(output_path.name + ".") or p.name.startswith(output_path.stem + "_data"))
    ]
    if sidecars:
        names = ", ".join(sorted(p.name for p in sidecars))
        raise RuntimeError(
            f"Export produced external data sidecar file(s) ({names}). "
            "WHIXPI requires a single self-contained ONNX file for atomic SHA-256 pinning."
        )


def export_onnx(plan: ExportPlan) -> dict[str, Any]:
    """Load official Meta MIT `demucs` weights, export to ONNX, and validate."""
    try:
        import torch
        from demucs.pretrained import get_model
    except ImportError as exc:
        raise RuntimeError(
            "Missing export dependencies. Install in an isolated build venv:\n"
            "  pip install torch demucs onnx onnxruntime numpy\n"
            f"Original error: {exc}"
        ) from exc

    output_path = Path(plan.output_path)
    output_path.parent.mkdir(parents=True, exist_ok=True)

    bag_or_model = get_model(plan.model_name)
    if hasattr(bag_or_model, "models"):
        models = list(bag_or_model.models)
        if len(models) != 1:
            raise RuntimeError(
                f"Model '{plan.model_name}' is a {len(models)}-model bag. "
                "Export a single-checkpoint MIT model such as 'htdemucs' for v1.0.1."
            )
        core_model = models[0]
    else:
        core_model = bag_or_model

    core_model.eval()
    core_model.cpu()

    sources = list(getattr(core_model, "sources", ()))
    if "vocals" not in sources:
        raise RuntimeError(
            f"Model '{plan.model_name}' sources {sources!r} do not include 'vocals'."
        )
    vocals_index = sources.index("vocals")

    class VocalsOnlyWrapper(torch.nn.Module):
        def __init__(self, inner: torch.nn.Module, stem_idx: int) -> None:
            super().__init__()
            self.inner = inner
            self.stem_idx = stem_idx

        def forward(self, mix: torch.Tensor) -> torch.Tensor:
            stems = self.inner(mix)
            return stems[:, self.stem_idx, :, :]

    export_module: torch.nn.Module = (
        VocalsOnlyWrapper(core_model, vocals_index)
        if plan.output_mode == "vocals"
        else core_model
    )
    export_module.eval()

    dummy_input = torch.zeros(plan.input_shape, dtype=torch.float32)

    try:
        torch.onnx.export(
            export_module,
            dummy_input,
            str(output_path),
            export_params=True,
            opset_version=plan.opset_version,
            do_constant_folding=True,
            input_names=[plan.input_name],
            output_names=[plan.output_name],
            dynamo=False,
        )
    except Exception as exc:  # pragma: no cover - requires torch/demucs
        raise RuntimeError(
            "ONNX export failed. Meta htdemucs uses complex STFT/iSTFT ops; verify "
            f"PyTorch/opset compatibility (opset={plan.opset_version}) or replace STFT/iSTFT "
            f"with real-valued equivalents before re-running. Root cause: {exc}"
        ) from exc

    if not output_path.is_file() or output_path.stat().st_size == 0:
        raise RuntimeError(f"Exported ONNX file is missing or empty: {output_path}")

    verify_single_file_output(output_path)

    # Structural verification with `onnx` if installed.
    onnx_checked = False
    try:
        import onnx

        proto = onnx.load(str(output_path))
        onnx.checker.check_model(proto)
        onnx_checked = True
    except ImportError:
        onnx_checked = False

    # Runtime shape & finiteness verification with `onnxruntime`.
    ort_verified = False
    observed_output_shape: list[int] | None = None
    if plan.verify_ort:
        try:
            import numpy as np
            import onnxruntime as ort
        except ImportError as exc:
            raise RuntimeError(
                "--verify-ort requires `onnxruntime` and `numpy` to be installed."
            ) from exc

        sess = ort.InferenceSession(str(output_path), providers=["CPUExecutionProvider"])
        t = np.arange(plan.segment_samples, dtype=np.float32) / float(plan.sample_rate_hz)
        wave = (0.25 * np.sin(2.0 * np.pi * 440.0 * t)).astype(np.float32)
        test_mix = np.stack([wave, wave], axis=0)[np.newaxis, :, :]
        outputs = sess.run([plan.output_name], {plan.input_name: test_mix})
        if not outputs:
            raise RuntimeError("ONNX Runtime returned no outputs during smoke verification.")
        arr = outputs[0]
        observed_output_shape = [int(d) for d in arr.shape]
        if observed_output_shape != plan.output_shape:
            raise RuntimeError(
                f"Output shape mismatch: expected {plan.output_shape}, got {observed_output_shape}"
            )
        if not np.all(np.isfinite(arr)):
            raise RuntimeError("ONNX Runtime output contains NaN or Inf values.")
        ort_verified = True

    byte_size = output_path.stat().st_size
    sha256_hex = compute_sha256_streaming(output_path)
    snippet = build_catalog_snippet(
        filename=output_path.name,
        release_url=plan.release_url,
        byte_size=byte_size,
        sha256_hex=sha256_hex,
        min_free_vram_mb=plan.min_free_vram_mb,
    )

    return {
        "status": "exported",
        "plan": asdict(plan),
        "bytes": byte_size,
        "sha256": sha256_hex,
        "onnx_checked": onnx_checked,
        "ort_verified": ort_verified,
        "observed_output_shape": observed_output_shape,
        "catalog_snippet": snippet,
    }


def parse_args(argv: list[str] | None = None) -> argparse.Namespace:
    parser = argparse.ArgumentParser(
        description=(
            "Export Meta's official MIT-licensed Demucs v4 (htdemucs) model to a "
            "verified single-file ONNX artifact and print its WHIXPI catalog.rs snippet."
        )
    )
    parser.add_argument(
        "--model",
        choices=ALLOWED_MIT_MODELS,
        default=DEFAULT_MODEL,
        help=f"Official MIT Demucs model name (default: {DEFAULT_MODEL}).",
    )
    parser.add_argument(
        "--output",
        default=str(DEFAULT_OUTPUT),
        help=f"Output single-file ONNX path (default: {DEFAULT_OUTPUT}).",
    )
    parser.add_argument(
        "--output-mode",
        choices=("vocals", "stems"),
        default="vocals",
        help="Export vocal-only stem [1, 2, N] or all stems [1, S, 2, N] (default: vocals).",
    )
    parser.add_argument(
        "--sample-rate",
        type=int,
        default=DEFAULT_SAMPLE_RATE,
        help=f"Model native sample rate in Hz (default: {DEFAULT_SAMPLE_RATE}).",
    )
    parser.add_argument(
        "--segment-samples",
        type=int,
        default=DEFAULT_SEGMENT_SAMPLES,
        help=(
            "Fixed segment length per inference window in samples "
            f"(default: {DEFAULT_SEGMENT_SAMPLES}, i.e., 7.8s @ 44.1 kHz)."
        ),
    )
    parser.add_argument(
        "--opset",
        type=int,
        default=DEFAULT_OPSET,
        help=f"ONNX opset version (default: {DEFAULT_OPSET}).",
    )
    parser.add_argument(
        "--repo",
        default=DEFAULT_REPO,
        help=f"GitHub repository slug for release URL (default: {DEFAULT_REPO}).",
    )
    parser.add_argument(
        "--release-tag",
        default=DEFAULT_RELEASE_TAG,
        help=f"GitHub release tag for pinned download URL (default: {DEFAULT_RELEASE_TAG}).",
    )
    parser.add_argument(
        "--verify-ort",
        action="store_true",
        help="Run an ONNX Runtime CPU smoke inference to verify output shape and finiteness.",
    )
    parser.add_argument(
        "--dry-run",
        action="store_true",
        help="Print the export plan and pending catalog.rs snippet without importing torch/demucs.",
    )
    parser.add_argument(
        "--json",
        action="store_true",
        help="Emit machine-readable JSON output.",
    )
    args = parser.parse_args(argv)
    if args.sample_rate <= 0:
        parser.error("--sample-rate must be positive")
    if args.segment_samples <= 0:
        parser.error("--segment-samples must be positive")
    if args.opset < 13:
        parser.error("--opset must be >= 13")
    return args


def render_human(result: dict[str, Any]) -> str:
    plan = result["plan"]
    lines = [
        f"WHIXPI Demucs v4 MIT ONNX Exporter [{result['status']}]",
        f"  Model          : {plan['model_name']} ({plan['license_id']})",
        f"  Upstream       : {plan['upstream_repo']}",
        f"  Output         : {plan['output_path']} (single-file required)",
        f"  Mode           : {plan['output_mode']}",
        f"  Sample rate    : {plan['sample_rate_hz']} Hz",
        f"  Segment        : {plan['segment_samples']} samples ({plan['segment_seconds']} s)",
        f"  Opset          : {plan['opset_version']}",
        f"  Input tensor   : {plan['input_name']} {plan['input_shape']} (float32)",
        f"  Output tensor  : {plan['output_name']} {plan['output_shape']} (float32)",
        f"  WHIXPI 16k WOLA: {plan['whixpi_16k_chunk_samples']} chunk / "
        f"{plan['whixpi_16k_overlap_samples']} overlap ({int(plan['whixpi_16k_overlap_ratio'] * 100)}%)",
        f"  Release URL    : {plan['release_url']}",
        f"  Bytes          : {result['bytes']}",
        f"  SHA-256        : {result['sha256']}",
        "",
        "--- crates/whixpi-models/src/catalog.rs snippet ---",
        result["catalog_snippet"],
    ]
    return "\n".join(lines)


def main(argv: list[str] | None = None) -> int:
    args = parse_args(argv)
    plan = build_export_plan(args)

    if args.dry_run:
        snippet = build_catalog_snippet(
            filename=Path(plan.output_path).name,
            release_url=plan.release_url,
            byte_size=0,
            sha256_hex=PENDING_SHA256,
            min_free_vram_mb=plan.min_free_vram_mb,
        )
        result = {
            "status": "dry-run",
            "plan": asdict(plan),
            "bytes": 0,
            "sha256": PENDING_SHA256,
            "onnx_checked": False,
            "ort_verified": False,
            "observed_output_shape": None,
            "catalog_snippet": snippet,
        }
    else:
        try:
            result = export_onnx(plan)
        except Exception as exc:
            print(f"ERROR: {exc}", file=sys.stderr)
            return 1

    if args.json:
        print(json.dumps(result, indent=2, ensure_ascii=False))
    else:
        print(render_human(result))
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
