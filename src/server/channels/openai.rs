//! OpenAI TTS Channel Implementation
//!
//! Complete implementation for OpenAI Text-to-Speech API
//! Supports: tts-1, tts-1-hd models with multiple voices

use async_trait::async_trait;
use std::sync::Arc;
use std::time::{Duration, Instant};

use sdkwork_open_core::transport::{HttpTransport, ReqwestTransport};
use sdkwork_open_openai::tts::{OpenAiTtsClient, OpenAiTtsRequest};

use crate::server::channels::traits::{CloudChannel, CloudChannelConfig, CloudChannelType};
use crate::server::types::{
    AudioFormat, Gender, SpeakerInfo, SpeakerSource, SynthesisRequest,
    SynthesisResponse, SynthesisStatus,
};

/// OpenAI TTS channel
pub struct OpenAiChannel {
    config: CloudChannelConfig,
    client: OpenAiTtsClient,
}

/// OpenAI voices
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OpenAiVoice {
    Alloy,
    Echo,
    Fable,
    Onyx,
    Nova,
    Shimmer,
}

impl OpenAiVoice {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Alloy => "alloy",
            Self::Echo => "echo",
            Self::Fable => "fable",
            Self::Onyx => "onyx",
            Self::Nova => "nova",
            Self::Shimmer => "shimmer",
        }
    }
    
    #[allow(clippy::should_implement_trait)]
    pub fn from_str(s: &str) -> Option<Self> {
        match s.to_lowercase().as_str() {
            "alloy" => Some(Self::Alloy),
            "echo" => Some(Self::Echo),
            "fable" => Some(Self::Fable),
            "onyx" => Some(Self::Onyx),
            "nova" => Some(Self::Nova),
            "shimmer" => Some(Self::Shimmer),
            _ => None,
        }
    }
    
    pub fn gender(&self) -> Gender {
        match self {
            Self::Alloy => Gender::Neutral,
            Self::Echo => Gender::Male,
            Self::Fable => Gender::Neutral,
            Self::Onyx => Gender::Male,
            Self::Nova => Gender::Female,
            Self::Shimmer => Gender::Female,
        }
    }
}

impl std::str::FromStr for OpenAiVoice {
    type Err = ();
    
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        Self::from_str(s).ok_or(())
    }
}

/// OpenAI models
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OpenAiModel {
    Tts1,
    Tts1Hd,
}

impl OpenAiModel {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Tts1 => "tts-1",
            Self::Tts1Hd => "tts-1-hd",
        }
    }
}

impl OpenAiChannel {
    /// Create new OpenAI channel
    pub fn new(config: CloudChannelConfig) -> Result<Self, String> {
        if config.api_key.trim().is_empty() {
            return Err("OpenAI API key is required".to_string());
        }
        let transport: Arc<dyn HttpTransport> = Arc::new(
            ReqwestTransport::new(Duration::from_secs(config.timeout.max(30)))
                .map_err(|error| format!("Failed to create HTTP client: {error}"))?,
        );
        let mut client = OpenAiTtsClient::new(config.api_key.clone(), transport);
        if let Some(base_url) = config
            .base_url
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty())
        {
            client = client.with_endpoint(base_url);
        }
        Ok(Self { config, client })
    }

    /// Map speaker to OpenAI voice
    fn map_speaker_to_voice(&self, speaker: &str) -> OpenAiVoice {
        // Try to match by name
        if let Some(voice) = OpenAiVoice::from_str(speaker) {
            return voice;
        }
        
        // Default to alloy for unknown speakers
        OpenAiVoice::Alloy
    }
    
    /// Map audio format to OpenAI format
    fn map_audio_format(&self, format: AudioFormat) -> &'static str {
        match format {
            AudioFormat::Mp3 => "mp3",
            AudioFormat::Wav => "wav",
            AudioFormat::Opus => "opus",
            AudioFormat::Aac => "aac",
            AudioFormat::Flac => "flac",
        }
    }
}

#[async_trait]
impl CloudChannel for OpenAiChannel {
    fn name(&self) -> &str {
        &self.config.name
    }
    
    fn channel_type(&self) -> CloudChannelType {
        CloudChannelType::Openai
    }
    
    async fn synthesize(&self, request: &SynthesisRequest) -> Result<SynthesisResponse, String> {
        let start_time = std::time::Instant::now();
        
        let voice = self.map_speaker_to_voice(&request.speaker);
        let model = request
            .model
            .as_deref()
            .map(|name| if name.contains("hd") { "tts-1-hd" } else { "tts-1" })
            .unwrap_or("tts-1")
            .to_string();
        let mut tts_request = OpenAiTtsRequest::new(request.text.clone(), voice.as_str());
        tts_request.model = model.clone();
        tts_request.response_format = self.map_audio_format(request.output_format).to_string();
        tts_request.speed = request.parameters.speed.clamp(0.25, 4.0);
        let audio_bytes = self
            .client
            .synthesize(&tts_request)
            .await
            .map_err(|error| format!("OpenAI API error: {error}"))?;

        // Convert to base64
        let audio_base64 = base64::Engine::encode(
            &base64::engine::general_purpose::STANDARD,
            &audio_bytes
        );
        
        // Estimate duration (OpenAI doesn't provide this, estimate from text length)
        let estimated_duration = (request.text.chars().count() as f32 / 15.0).max(0.5);
        
        Ok(SynthesisResponse {
            request_id: uuid::Uuid::new_v4().to_string(),
            status: SynthesisStatus::Success,
            audio: Some(audio_base64),
            audio_url: None,
            duration: Some(estimated_duration),
            sample_rate: Some(24000),
            format: Some(request.output_format),
            error: None,
            processing_time_ms: Some(start_time.elapsed().as_millis() as u64),
            channel: Some("openai".to_string()),
            model: Some(model),
        })
    }
    
    async fn list_speakers(&self) -> Result<Vec<SpeakerInfo>, String> {
        Ok(vec![
            SpeakerInfo {
                id: "alloy".to_string(),
                name: "Alloy".to_string(),
                description: Some("Neutral, versatile voice suitable for most use cases".to_string()),
                gender: Some(Gender::Neutral),
                age: None,
                languages: vec!["en".to_string()],
                source: SpeakerSource::Cloud {
                    channel: "openai".to_string(),
                },
                preview_url: Some("https://cdn.openai.com/speech/samples/alloy.mp3".to_string()),
                tags: vec!["neutral".to_string(), "versatile".to_string()],
                created_at: None,
                updated_at: None,
            },
            SpeakerInfo {
                id: "echo".to_string(),
                name: "Echo".to_string(),
                description: Some("Warm, rounded voice with a friendly tone".to_string()),
                gender: Some(Gender::Male),
                age: Some(crate::server::types::AgeRange::Adult),
                languages: vec!["en".to_string()],
                source: SpeakerSource::Cloud {
                    channel: "openai".to_string(),
                },
                preview_url: Some("https://cdn.openai.com/speech/samples/echo.mp3".to_string()),
                tags: vec!["warm".to_string(), "friendly".to_string()],
                created_at: None,
                updated_at: None,
            },
            SpeakerInfo {
                id: "fable".to_string(),
                name: "Fable".to_string(),
                description: Some("British accent, expressive and animated".to_string()),
                gender: Some(Gender::Neutral),
                age: None,
                languages: vec!["en-GB".to_string()],
                source: SpeakerSource::Cloud {
                    channel: "openai".to_string(),
                },
                preview_url: Some("https://cdn.openai.com/speech/samples/fable.mp3".to_string()),
                tags: vec!["british".to_string(), "expressive".to_string()],
                created_at: None,
                updated_at: None,
            },
            SpeakerInfo {
                id: "onyx".to_string(),
                name: "Onyx".to_string(),
                description: Some("Deep, resonant voice with authority".to_string()),
                gender: Some(Gender::Male),
                age: Some(crate::server::types::AgeRange::Adult),
                languages: vec!["en".to_string()],
                source: SpeakerSource::Cloud {
                    channel: "openai".to_string(),
                },
                preview_url: Some("https://cdn.openai.com/speech/samples/onyx.mp3".to_string()),
                tags: vec!["deep".to_string(), "authoritative".to_string()],
                created_at: None,
                updated_at: None,
            },
            SpeakerInfo {
                id: "nova".to_string(),
                name: "Nova".to_string(),
                description: Some("Bright, enthusiastic voice with energy".to_string()),
                gender: Some(Gender::Female),
                age: Some(crate::server::types::AgeRange::Young),
                languages: vec!["en".to_string()],
                source: SpeakerSource::Cloud {
                    channel: "openai".to_string(),
                },
                preview_url: Some("https://cdn.openai.com/speech/samples/nova.mp3".to_string()),
                tags: vec!["bright".to_string(), "enthusiastic".to_string()],
                created_at: None,
                updated_at: None,
            },
            SpeakerInfo {
                id: "shimmer".to_string(),
                name: "Shimmer".to_string(),
                description: Some("Soft, gentle voice with a calming presence".to_string()),
                gender: Some(Gender::Female),
                age: Some(crate::server::types::AgeRange::Adult),
                languages: vec!["en".to_string()],
                source: SpeakerSource::Cloud {
                    channel: "openai".to_string(),
                },
                preview_url: Some("https://cdn.openai.com/speech/samples/shimmer.mp3".to_string()),
                tags: vec!["soft".to_string(), "gentle".to_string(), "calming".to_string()],
                created_at: None,
                updated_at: None,
            },
        ])
    }
    
    async fn list_models(&self) -> Result<Vec<String>, String> {
        Ok(vec![
            "tts-1".to_string(),
            "tts-1-hd".to_string(),
        ])
    }
    
    fn config(&self) -> &CloudChannelConfig {
        &self.config
    }
    
    async fn health_check(&self) -> bool {
        self.client.list_models().await.is_ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    
    #[test]
    fn test_voice_from_str() {
        assert_eq!(OpenAiVoice::from_str("alloy"), Some(OpenAiVoice::Alloy));
        assert_eq!(OpenAiVoice::from_str("ALLOY"), Some(OpenAiVoice::Alloy));
        assert_eq!(OpenAiVoice::from_str("unknown"), None);
    }
    
    #[test]
    fn test_voice_gender() {
        assert_eq!(OpenAiVoice::Alloy.gender(), Gender::Neutral);
        assert_eq!(OpenAiVoice::Echo.gender(), Gender::Male);
        assert_eq!(OpenAiVoice::Nova.gender(), Gender::Female);
    }
}
