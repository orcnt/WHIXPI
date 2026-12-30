use whixpi_core::{AudioChunk, DiarizerEngine, Result, SentenceRecord, SpeakerTurn};

/// Default no-op diarizer when `enable_diarization = false`.
#[derive(Debug, Default)]
pub struct DisabledDiarizer;

impl DiarizerEngine for DisabledDiarizer {
    fn name(&self) -> &'static str {
        "disabled"
    }

    fn diarize(&mut self, _chunk: &AudioChunk) -> Result<Vec<SpeakerTurn>> {
        Ok(Vec::new())
    }
}

/// Assigns the dominant overlapping speaker ID to each timed `SentenceRecord`.
pub fn assign_speakers_to_sentences(sentences: &mut [SentenceRecord], turns: &[SpeakerTurn]) {
    if turns.is_empty() {
        return;
    }

    for sentence in sentences.iter_mut() {
        let (Some(s_start), Some(s_end)) = (sentence.start, sentence.end) else {
            continue;
        };
        if !s_start.is_finite() || !s_end.is_finite() || s_end <= s_start {
            continue;
        }

        let mut best_speaker: Option<&str> = None;
        let mut best_overlap = 0.0f64;

        for turn in turns {
            if !turn.start_seconds.is_finite()
                || !turn.end_seconds.is_finite()
                || turn.end_seconds <= turn.start_seconds
            {
                continue;
            }
            let ov_start = s_start.max(turn.start_seconds);
            let ov_end = s_end.min(turn.end_seconds);
            let overlap = (ov_end - ov_start).max(0.0);
            if overlap > best_overlap {
                best_overlap = overlap;
                best_speaker = Some(turn.speaker_id.as_str());
            }
        }

        if let Some(spk) = best_speaker {
            sentence.speaker = Some(spk.to_string());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn assigns_dominant_overlapping_speaker() {
        let mut sentences = vec![SentenceRecord {
            id: 1,
            text: "Merhaba.".to_string(),
            start: Some(1.0),
            end: Some(4.0),
            speaker: None,
        }];
        let turns = vec![
            SpeakerTurn {
                speaker_id: "SPEAKER_00".to_string(),
                start_seconds: 0.0,
                end_seconds: 1.5,
            },
            SpeakerTurn {
                speaker_id: "SPEAKER_01".to_string(),
                start_seconds: 1.5,
                end_seconds: 5.0,
            },
        ];
        assign_speakers_to_sentences(&mut sentences, &turns);
        assert_eq!(sentences[0].speaker.as_deref(), Some("SPEAKER_01"));
    }

    #[test]
    fn skips_non_finite_turns_and_sentences_without_corrupting_assignments() {
        let mut sentences = vec![
            SentenceRecord {
                id: 1,
                text: "NaN sentence".to_string(),
                start: Some(f64::NAN),
                end: Some(2.0),
                speaker: None,
            },
            SentenceRecord {
                id: 2,
                text: "Inf sentence".to_string(),
                start: Some(0.0),
                end: Some(f64::INFINITY),
                speaker: None,
            },
            SentenceRecord {
                id: 3,
                text: "Normal".to_string(),
                start: Some(1.0),
                end: Some(3.0),
                speaker: None,
            },
        ];
        let turns = vec![
            SpeakerTurn {
                speaker_id: "BAD_NAN".to_string(),
                start_seconds: f64::NAN,
                end_seconds: 5.0,
            },
            SpeakerTurn {
                speaker_id: "BAD_INF".to_string(),
                start_seconds: 0.0,
                end_seconds: f64::INFINITY,
            },
            SpeakerTurn {
                speaker_id: "SPEAKER_OK".to_string(),
                start_seconds: 1.5,
                end_seconds: 2.5,
            },
        ];
        assign_speakers_to_sentences(&mut sentences, &turns);
        assert_eq!(sentences[0].speaker, None);
        assert_eq!(sentences[1].speaker, None);
        assert_eq!(sentences[2].speaker.as_deref(), Some("SPEAKER_OK"));
    }
}
