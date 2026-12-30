//! Silero VAD ONNX wrapper using `ort 2.0.0-rc.15` (`load-dynamic`).
//!
//! Uses Silero VAD v5/v6 stateful 512-sample @ 16 kHz framing with 64-sample rolling context
//! (`[1, 576]` audio input, `[2, 1, 128]` recurrent state, scalar `int64` sample rate `16000`).
//! Missing ONNX model or runtime DLL returns [`WhixpiError::ModelNotFound`] cleanly without panicking.

use std::ffi::OsString;
use std::path::{Path, PathBuf};

use ort::session::Session;
use ort::value::Tensor;
use whixpi_core::{ModePreset, Result, SAMPLE_RATE_HZ, SpeechSegment, VadEngine, WhixpiError};

use crate::segments::segments_from_frame_probs;

/// New audio samples fed per Silero inference step at 16 kHz (32 ms).
pub const SILERO_WINDOW_SAMPLES: usize = 512;
/// Trailing context samples prepended to each 512-sample window (v5/v6 layout).
pub const SILERO_CONTEXT_SAMPLES: usize = 64;
/// Total `[1, 576]` input length for Silero v5/v6.
pub const SILERO_INPUT_SAMPLES: usize = SILERO_CONTEXT_SAMPLES + SILERO_WINDOW_SAMPLES;
/// Recurrent LSTM/RNN hidden state elements (`[2, 1, 128]`).
const SILERO_STATE_LEN: usize = 2 * 128;

#[cfg(windows)]
const ORT_DYLIB_NAME: &str = "onnxruntime.dll";
#[cfg(target_os = "macos")]
const ORT_DYLIB_NAME: &str = "libonnxruntime.dylib";
#[cfg(all(not(windows), not(target_os = "macos")))]
const ORT_DYLIB_NAME: &str = "libonnxruntime.so";

/// Stateful ONNX Runtime Silero VAD engine implementing [`VadEngine`].
pub struct SileroVad {
    session: Session,
    context: [f32; SILERO_CONTEXT_SAMPLES],
    state: Vec<f32>,
}

impl SileroVad {
    /// Loads `silero_vad.onnx` dynamically without bundling proprietary DLLs or telemetry.
    ///
    /// Returns [`WhixpiError::ModelNotFound`] if the model file or ONNX Runtime shared library
    /// is missing or cannot be initialized.
    pub fn load(model_path: &Path, ort_dylib_path: Option<&Path>) -> Result<Self> {
        if !model_path.is_file() {
            return Err(WhixpiError::ModelNotFound(
                "silero_vad.onnx model file is not installed".to_string(),
            ));
        }

        let env_builder = Self::init_env_builder(
            ort_dylib_path,
            std::env::current_exe()
                .ok()
                .and_then(|p| p.parent().map(Path::to_path_buf))
                .as_deref(),
            std::env::var_os("PATH"),
        )?;

        let env = env_builder
            .with_name("whixpi-vad")
            .with_telemetry(false)
            .build()
            .map_err(|_| {
                WhixpiError::ModelNotFound(
                    "failed to initialize ONNX Runtime environment for Silero VAD".to_string(),
                )
            })?;

        Self::load_with_env(model_path, &env)
    }

    fn resolve_ort_dylib(
        ort_dylib_path: Option<&Path>,
        exe_dir: Option<&Path>,
        env_path: Option<OsString>,
    ) -> Result<PathBuf> {
        if let Some(dll_path) = ort_dylib_path {
            if !dll_path.is_file() {
                return Err(WhixpiError::ModelNotFound(
                    "ONNX Runtime shared library is not installed".to_string(),
                ));
            }
            return Ok(dll_path.to_path_buf());
        }

        if let Some(dir) = exe_dir {
            let sibling = dir.join(ORT_DYLIB_NAME);
            if sibling.is_file() {
                return Ok(sibling);
            }
        }

        if let Some(path_var) = env_path {
            for dir in std::env::split_paths(&path_var) {
                if !dir.is_absolute() {
                    continue;
                }
                let candidate = dir.join(ORT_DYLIB_NAME);
                if candidate.is_file() {
                    return Ok(candidate);
                }
            }
        }

        Err(WhixpiError::ModelNotFound(
            "ONNX Runtime shared library not found (pass explicit path or place alongside executable)"
                .to_string(),
        ))
    }

    fn init_env_builder(
        ort_dylib_path: Option<&Path>,
        exe_dir: Option<&Path>,
        env_path: Option<OsString>,
    ) -> Result<ort::environment::EnvironmentBuilder> {
        let resolved = Self::resolve_ort_dylib(ort_dylib_path, exe_dir, env_path)?;
        ort::init_from(&resolved).map_err(|_| {
            WhixpiError::ModelNotFound(
                "failed to dynamically load ONNX Runtime library for Silero VAD".to_string(),
            )
        })
    }

    /// Loads `silero_vad.onnx` using a caller-supplied shared ONNX Runtime [`ort::environment::Environment`].
    ///
    /// Required when running Silero VAD alongside other ONNX models in the same process because
    /// `ort 2.0.0-rc.15` permits only one `Environment` per process.
    pub fn load_with_env(model_path: &Path, env: &ort::environment::Environment) -> Result<Self> {
        if !model_path.is_file() {
            return Err(WhixpiError::ModelNotFound(
                "silero_vad.onnx model file is not installed".to_string(),
            ));
        }

        let session = Session::builder(env)
            .map_err(|_| {
                WhixpiError::Platform("failed to create Silero VAD session builder".to_string())
            })?
            .with_intra_threads(1)
            .map_err(|_| {
                WhixpiError::Platform("failed to set Silero VAD thread count".to_string())
            })?
            .commit_from_file(model_path)
            .map_err(|_| {
                WhixpiError::ModelNotFound(
                    "failed to load silero_vad.onnx graph into ONNX Runtime".to_string(),
                )
            })?;

        Ok(Self {
            session,
            context: [0.0; SILERO_CONTEXT_SAMPLES],
            state: vec![0.0; SILERO_STATE_LEN],
        })
    }

    /// Convenience loader checking `<models_dir>/silero_vad.onnx` and optional sibling ORT DLL.
    pub fn from_models_dir(models_dir: &Path) -> Result<Self> {
        let model_path = models_dir.join("silero_vad.onnx");
        let sibling_dll = models_dir.join(ORT_DYLIB_NAME);
        let dll_opt = if sibling_dll.is_file() {
            Some(sibling_dll.as_path())
        } else {
            None
        };
        Self::load(&model_path, dll_opt)
    }

    /// Resets rolling audio context and recurrent hidden state to zeros.
    pub fn reset(&mut self) {
        self.context = [0.0; SILERO_CONTEXT_SAMPLES];
        self.state.fill(0.0);
    }

    fn infer_window(&mut self, window: &[f32]) -> Result<f32> {
        let mut input_buf = vec![0.0_f32; SILERO_INPUT_SAMPLES];
        input_buf[..SILERO_CONTEXT_SAMPLES].copy_from_slice(&self.context);

        let copy_len = window.len().min(SILERO_WINDOW_SAMPLES);
        for (dst, &src) in input_buf[SILERO_CONTEXT_SAMPLES..SILERO_CONTEXT_SAMPLES + copy_len]
            .iter_mut()
            .zip(&window[..copy_len])
        {
            *dst = if src.is_finite() { src } else { 0.0 };
        }

        let next_context: [f32; SILERO_CONTEXT_SAMPLES] = input_buf
            [SILERO_WINDOW_SAMPLES..SILERO_INPUT_SAMPLES]
            .try_into()
            .map_err(|_| {
                WhixpiError::Platform("silero context slice length mismatch".to_string())
            })?;

        let input_tensor = Tensor::from_array(([1_usize, SILERO_INPUT_SAMPLES], input_buf))
            .map_err(|_| {
                WhixpiError::Platform("failed to construct Silero input tensor".to_string())
            })?;
        let state_tensor =
            Tensor::from_array(([2_usize, 1, 128], self.state.clone())).map_err(|_| {
                WhixpiError::Platform("failed to construct Silero state tensor".to_string())
            })?;
        let sr_tensor = Tensor::from_array(([] as [usize; 0], vec![i64::from(SAMPLE_RATE_HZ)]))
            .map_err(|_| {
                WhixpiError::Platform("failed to construct Silero sample-rate tensor".to_string())
            })?;

        let outputs = self
            .session
            .run(ort::inputs![
                "input" => input_tensor,
                "state" => state_tensor,
                "sr" => sr_tensor,
            ])
            .map_err(|_| WhixpiError::Platform("Silero VAD inference failed".to_string()))?;

        let output_val = outputs.get("output").ok_or_else(|| {
            WhixpiError::Platform("Silero VAD model missing 'output' tensor".to_string())
        })?;
        let (_out_shape, out_data) = output_val.try_extract_tensor::<f32>().map_err(|_| {
            WhixpiError::Platform("failed to extract Silero VAD speech probability".to_string())
        })?;
        let prob = out_data
            .first()
            .copied()
            .filter(|p| p.is_finite())
            .unwrap_or(0.0)
            .clamp(0.0, 1.0);

        let state_val = outputs.get("stateN").ok_or_else(|| {
            WhixpiError::Platform("Silero VAD model missing 'stateN' tensor".to_string())
        })?;
        let (_state_shape, state_data) = state_val.try_extract_tensor::<f32>().map_err(|_| {
            WhixpiError::Platform("failed to extract Silero VAD updated state".to_string())
        })?;
        if state_data.len() == SILERO_STATE_LEN {
            self.state.copy_from_slice(state_data);
        }
        self.context = next_context;

        Ok(prob)
    }
}

impl VadEngine for SileroVad {
    fn name(&self) -> &'static str {
        "silero_vad"
    }

    fn detect_speech(
        &mut self,
        samples_16k: &[f32],
        preset: &ModePreset,
    ) -> Result<Vec<SpeechSegment>> {
        if samples_16k.is_empty() {
            return Ok(Vec::new());
        }

        self.reset();
        let mut probs = Vec::with_capacity(samples_16k.len().div_ceil(SILERO_WINDOW_SAMPLES));
        for chunk in samples_16k.chunks(SILERO_WINDOW_SAMPLES) {
            probs.push(self.infer_window(chunk)?);
        }

        Ok(segments_from_frame_probs(
            &probs,
            SILERO_WINDOW_SAMPLES,
            samples_16k.len(),
            preset,
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_model_returns_model_not_found_without_panic() {
        let missing = Path::new("definitely_missing_whixpi_silero_vad_test.onnx");
        let err = SileroVad::load(missing, None);
        assert!(matches!(err, Err(WhixpiError::ModelNotFound(_))));
    }

    #[test]
    fn missing_models_dir_returns_model_not_found() {
        let missing_dir = Path::new("definitely_missing_whixpi_models_dir");
        let err = SileroVad::from_models_dir(missing_dir);
        assert!(matches!(err, Err(WhixpiError::ModelNotFound(_))));
    }

    #[test]
    fn missing_ort_dylib_returns_model_not_found_without_panic() {
        let err = SileroVad::init_env_builder(None, None, None);
        assert!(matches!(err, Err(WhixpiError::ModelNotFound(_))));

        let missing_explicit = Path::new("definitely_missing_onnxruntime_lib.dll");
        let err_explicit = SileroVad::init_env_builder(Some(missing_explicit), None, None);
        assert!(matches!(err_explicit, Err(WhixpiError::ModelNotFound(_))));
    }
}
