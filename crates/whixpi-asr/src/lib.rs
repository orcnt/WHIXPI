pub mod mel;
pub mod onnx_parakeet;
pub mod stitcher;
pub mod subprocess_runner;

pub use mel::nemo_log_mel_128;
pub use onnx_parakeet::{
    AudioWindow, ParakeetOnnxConfig, ParakeetOnnxEngine, plan_parakeet_windows,
    stitch_parakeet_windows, stitch_parakeet_windows_for_language,
};
pub use stitcher::{ChunkWords, stitch_overlapping_chunks, stitch_overlapping_chunks_for_language};
pub use subprocess_runner::{
    GgmlBackendKind, GgmlSubprocessConfig, GgmlSubprocessEngine, parse_transcribe_cpp_output,
    parse_whisper_cli_json,
};
