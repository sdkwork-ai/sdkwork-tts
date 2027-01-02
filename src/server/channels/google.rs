//! Google Cloud Text-to-Speech Channel Implementation
//!
//! Complete implementation for Google Cloud TTS API
//! Supports: WaveNet, Neural2, Studio voices with multiple languages

use async_trait::async_trait;
use std::sync::Arc;
use std::time::Duration;

use sdkwork_open_core::transport::{HttpTransport, ReqwestTransport};
use sdkwork_open_google::tts::{
    GoogleTtsAudioConfig, GoogleTtsClient, GoogleTtsInput, GoogleTtsSynthesisRequest,
    GoogleTtsVoiceSelection,
};

use crate::server::channels::traits::{CloudChannel, CloudChannelConfig, CloudChannelType};
use crate::server::types::{
    AudioFormat, Gender, SpeakerInfo, SpeakerSource, SynthesisRequest,
    SynthesisResponse as TtsSynthesisResponse, SynthesisStatus,
};

/// Google Cloud TTS channel
pub struct GoogleCloudChannel {
    config: CloudChannelConfig,
    client: GoogleTtsClient,
}

/// Google Cloud TTS voices
#[derive(Debug, Clone)]
pub struct GoogleVoice {
    pub id: String,
    pub name: String,
    pub language: String,
    pub gender: Gender,
    pub quality: VoiceQuality,
}

/// Voice quality levels
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VoiceQuality {
    Standard,
    WaveNet,
    Neural2,
    Studio,
}

impl VoiceQuality {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Standard => "STANDARD",
            Self::WaveNet => "WAVENET",
            Self::Neural2 => "NEURAL2",
            Self::Studio => "STUDIO",
        }
    }
}


impl GoogleCloudChannel {
    /// Create new Google Cloud channel
    pub fn new(config: CloudChannelConfig) -> Result<Self, String> {
        if config.api_key.trim().is_empty() {
            return Err("Google Cloud API key is required".to_string());
        }
        let transport: Arc<dyn HttpTransport> = Arc::new(
            ReqwestTransport::new(Duration::from_secs(config.timeout.max(30)))
                .map_err(|error| format!("Failed to create HTTP client: {error}"))?,
        );
        let project_id = config
            .app_id
            .clone()
            .unwrap_or_else(|| "default".to_string());
        let mut client = GoogleTtsClient::new(project_id, config.api_key.clone(), transport);
        if let Some(base_url) = config
            .base_url
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty())
        {
            client = client.with_origin(base_url);
        }
        Ok(Self { config, client })
    }

    /// Map speaker to Google voice
    fn map_speaker_to_voice(&self, speaker: &str) -> GoogleVoice {
        // Try to match by name
        let speaker_lower = speaker.to_lowercase();
        
        // Common Google voices
        if speaker_lower.contains("en-us") || speaker_lower.contains("english") {
            if speaker_lower.contains("female") || speaker_lower.contains("f") {
                return GoogleVoice {
                    id: "en-US-Neural2-F".to_string(),
                    name: "en-US-Neural2-F".to_string(),
                    language: "en-US".to_string(),
                    gender: Gender::Female,
                    quality: VoiceQuality::Neural2,
                };
            } else {
                return GoogleVoice {
                    id: "en-US-Neural2-D".to_string(),
                    name: "en-US-Neural2-D".to_string(),
                    language: "en-US".to_string(),
                    gender: Gender::Male,
                    quality: VoiceQuality::Neural2,
                };
            }
        }
        
        // Default voice
        GoogleVoice {
            id: "en-US-Neural2-F".to_string(),
            name: "en-US-Neural2-F".to_string(),
            language: "en-US".to_string(),
            gender: Gender::Female,
            quality: VoiceQuality::Neural2,
        }
    }
    
    /// Map audio format to Google encoding
    fn map_audio_format(&self, format: AudioFormat) -> (&'static str, i32) {
        match format {
            AudioFormat::Wav => ("LINEAR16", 24000),
            AudioFormat::Mp3 => ("MP3", 24000),
            AudioFormat::Flac => ("FLAC", 24000),
            AudioFormat::Opus => ("OGG_OPUS", 24000),
            AudioFormat::Aac => ("MP3", 24000), // AAC not directly supported, use MP3
        }
    }
    
}

#[async_trait]
impl CloudChannel for GoogleCloudChannel {
    fn name(&self) -> &str {
        &self.config.name
    }
    
    fn channel_type(&self) -> CloudChannelType {
        CloudChannelType::Google
    }
    
    async fn synthesize(&self, request: &SynthesisRequest) -> Result<TtsSynthesisResponse, String> {
        let start_time = std::time::Instant::now();
        
        // Map speaker to voice
        let voice = self.map_speaker_to_voice(&request.speaker);
        
        // Map audio format
        let (encoding, sample_rate) = self.map_audio_format(request.output_format);
        
        let synthesis_body = GoogleTtsSynthesisRequest {
            input: GoogleTtsInput {
                text: request.text.clone(),
            },
            voice: GoogleTtsVoiceSelection {
                language_code: request
                    .language
                    .clone()
                    .unwrap_or_else(|| "en-US".to_string()),
                name: voice.name.clone(),
                ssml_gender: match voice.gender {
                    Gender::Female => "FEMALE".to_string(),
                    Gender::Male => "MALE".to_string(),
                    Gender::Neutral => "NEUTRAL".to_string(),
                },
            },
            audio_config: GoogleTtsAudioConfig {
                audio_encoding: encoding.to_string(),
                sample_rate_hertz: sample_rate,
                speaking_rate: request.parameters.speed.clamp(0.25, 4.0),
                pitch: request.parameters.pitch.clamp(-20.0, 20.0),
                volume_gain_db: request.parameters.volume.clamp(-96.0, 16.0),
            },
        };
        let synthesis_result = self
            .client
            .synthesize(&synthesis_body)
            .await
            .map_err(|error| format!("Google Cloud TTS API error: {error}"))?;

        // Estimate duration
        let estimated_duration = (request.text.chars().count() as f32 / 15.0).max(0.5);
        
        Ok(TtsSynthesisResponse {
            request_id: uuid::Uuid::new_v4().to_string(),
            status: SynthesisStatus::Success,
            audio: Some(synthesis_result.audio_content),
            audio_url: None,
            duration: Some(estimated_duration),
            sample_rate: Some(sample_rate as u32),
            format: Some(request.output_format),
            error: None,
            processing_time_ms: Some(start_time.elapsed().as_millis() as u64),
            channel: Some("google".to_string()),
            model: Some(format!("{}-{}", voice.name, voice.quality.as_str())),
        })
    }
    
    async fn list_speakers(&self) -> Result<Vec<SpeakerInfo>, String> {
        // Return a selection of popular Google Cloud voices
        Ok(vec![
            SpeakerInfo {
                id: "en-US-Neural2-F".to_string(),
                name: "en-US-Neural2-F".to_string(),
                description: Some("High-quality female voice with natural intonation".to_string()),
                gender: Some(Gender::Female),
                age: None,
                languages: vec!["en-US".to_string()],
                source: SpeakerSource::Cloud {
                    channel: "google".to_string(),
                },
                preview_url: None,
                tags: vec!["neural2".to_string(), "female".to_string()],
                created_at: None,
                updated_at: None,
            },
            SpeakerInfo {
                id: "en-US-Neural2-D".to_string(),
                name: "en-US-Neural2-D".to_string(),
                description: Some("High-quality male voice with natural intonation".to_string()),
                gender: Some(Gender::Male),
                age: None,
                languages: vec!["en-US".to_string()],
                source: SpeakerSource::Cloud {
                    channel: "google".to_string(),
                },
                preview_url: None,
                tags: vec!["neural2".to_string(), "male".to_string()],
                created_at: None,
                updated_at: None,
            },
            SpeakerInfo {
                id: "en-GB-Neural2-A".to_string(),
                name: "en-GB-Neural2-A".to_string(),
                description: Some("British English female voice".to_string()),
                gender: Some(Gender::Female),
                age: None,
                languages: vec!["en-GB".to_string()],
                source: SpeakerSource::Cloud {
                    channel: "google".to_string(),
                },
                preview_url: None,
                tags: vec!["neural2".to_string(), "british".to_string()],
                created_at: None,
                updated_at: None,
            },
            SpeakerInfo {
                id: "zh-CN-Neural2-A".to_string(),
                name: "zh-CN-Neural2-A".to_string(),
                description: Some("Mandarin Chinese female voice".to_string()),
                gender: Some(Gender::Female),
                age: None,
                languages: vec!["zh-CN".to_string()],
                source: SpeakerSource::Cloud {
                    channel: "google".to_string(),
                },
                preview_url: None,
                tags: vec!["neural2".to_string(), "chinese".to_string()],
                created_at: None,
                updated_at: None,
            },
            SpeakerInfo {
                id: "ja-JP-Neural2-B".to_string(),
                name: "ja-JP-Neural2-B".to_string(),
                description: Some("Japanese female voice".to_string()),
                gender: Some(Gender::Female),
                age: None,
                languages: vec!["ja-JP".to_string()],
                source: SpeakerSource::Cloud {
                    channel: "google".to_string(),
                },
                preview_url: None,
                tags: vec!["neural2".to_string(), "japanese".to_string()],
                created_at: None,
                updated_at: None,
            },
        ])
    }
    
    async fn list_models(&self) -> Result<Vec<String>, String> {
        Ok(vec![
            "Standard".to_string(),
            "WaveNet".to_string(),
            "Neural2".to_string(),
            "Studio".to_string(),
        ])
    }
    
    fn config(&self) -> &CloudChannelConfig {
        &self.config
    }
    
    async fn health_check(&self) -> bool {
        self.client.list_voices().await.is_ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::server::channels::CloudChannelType;
    
    #[test]
    fn test_audio_format_mapping() {
        let config = CloudChannelConfig {
            name: "google".to_string(),
            channel_type: CloudChannelType::Google,
            api_key: "test".to_string(),
            api_secret: None,
            app_id: Some("test-project".to_string()),
            base_url: None,
            models: vec![],
            default_model: None,
            timeout: 30,
            retries: 3,
        };
        let channel = GoogleCloudChannel::new(config).unwrap();
        
        assert_eq!(channel.map_audio_format(AudioFormat::Wav), ("LINEAR16", 24000));
        assert_eq!(channel.map_audio_format(AudioFormat::Mp3), ("MP3", 24000));
    }
}
