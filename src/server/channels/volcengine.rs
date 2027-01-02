//! Volcengine (火山引擎) TTS Channel Implementation
//!
//! Complete implementation for Volcengine Text-to-Speech API
//! Supports: Multi-language voices with high quality neural synthesis

use async_trait::async_trait;
use std::sync::Arc;
use std::time::Duration;

use sdkwork_open_core::transport::{HttpTransport, ReqwestTransport};
use sdkwork_open_volcengine::tts::{VolcengineTtsClient, VolcengineTtsRequest};

use crate::server::channels::traits::{CloudChannel, CloudChannelConfig, CloudChannelType};
use crate::server::types::{
    AudioFormat, Gender, SpeakerInfo, SpeakerSource, SynthesisRequest,
    SynthesisResponse, SynthesisStatus,
};

/// Volcengine TTS channel.
pub struct VolcengineChannel {
    config: CloudChannelConfig,
    client: VolcengineTtsClient,
}

impl VolcengineChannel {
    /// Create new Volcengine channel
    pub fn new(config: CloudChannelConfig) -> Result<Self, String> {
        if config.api_key.trim().is_empty() {
            return Err("Volcengine Access Key is required".to_string());
        }
        if config.api_secret.is_none() {
            return Err("Volcengine Secret Key is required".to_string());
        }
        let transport: Arc<dyn HttpTransport> = Arc::new(
            ReqwestTransport::new(Duration::from_secs(config.timeout.max(30)))
                .map_err(|error| format!("Failed to create HTTP client: {error}"))?,
        );
        let secret = config.api_secret.clone().unwrap_or_default();
        let mut client =
            VolcengineTtsClient::new(config.api_key.clone(), secret, transport);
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

    /// Map speaker to Volcengine voice
    fn map_speaker_to_voice(&self, speaker: &str) -> String {
        let speaker_lower = speaker.to_lowercase();
        
        // Common Volcengine voices
        if speaker_lower.contains("zh") || speaker_lower.contains("chinese") {
            if speaker_lower.contains("female") || speaker_lower.contains("f") {
                return "BV001_streaming".to_string(); // Chinese female
            } else {
                return "BV002_streaming".to_string(); // Chinese male
            }
        }
        
        if speaker_lower.contains("en") || speaker_lower.contains("english") {
            if speaker_lower.contains("female") || speaker_lower.contains("f") {
                return "BV005_streaming".to_string(); // English female
            } else {
                return "BV006_streaming".to_string(); // English male
            }
        }
        
        // Default voice
        "BV001_streaming".to_string()
    }
    
    /// Map audio format to Volcengine encoding
    fn map_audio_format(&self, format: AudioFormat) -> &'static str {
        match format {
            AudioFormat::Wav => "wav",
            AudioFormat::Mp3 => "mp3",
            AudioFormat::Flac => "flac",
            AudioFormat::Opus => "ogg",
            AudioFormat::Aac => "aac",
        }
    }
    
    /// Get app ID from config
    fn get_app_id(&self) -> String {
        self.config.app_id.clone()
            .unwrap_or_else(|| "default".to_string())
    }
}

#[async_trait]
impl CloudChannel for VolcengineChannel {
    fn name(&self) -> &str {
        &self.config.name
    }
    
    fn channel_type(&self) -> CloudChannelType {
        CloudChannelType::Volcano
    }
    
    async fn synthesize(&self, request: &SynthesisRequest) -> Result<SynthesisResponse, String> {
        let voice_type = self.map_speaker_to_voice(&request.speaker);
        let encoding = self.map_audio_format(request.output_format);
        let appid = self
            .config
            .app_id
            .clone()
            .unwrap_or_else(|| "default".to_string());
        let mut tts_request = VolcengineTtsRequest::new(
            appid,
            self.config.api_key.clone(),
            request.text.clone(),
        );
        tts_request.voice_type = voice_type;
        tts_request.encoding = encoding.to_string();
        tts_request.speed_ratio = request.parameters.speed.clamp(0.5, 2.0);
        tts_request.volume_ratio = request.parameters.volume.clamp(0.1, 3.0);
        tts_request.pitch_ratio = request.parameters.pitch.clamp(0.5, 2.0);
        let started = std::time::Instant::now();
        let tts_response = self
            .client
            .synthesize(&tts_request)
            .await
            .map_err(|error| format!("Volcengine TTS API error: {error}"))?;

        // Estimate duration
        let estimated_duration = (request.text.chars().count() as f32 / 15.0).max(0.5);
        
        Ok(SynthesisResponse {
            request_id: tts_response.reqid,
            status: SynthesisStatus::Success,
            audio: Some(tts_response.audio_base64),
            audio_url: None,
            duration: Some(estimated_duration),
            sample_rate: Some(24000),
            format: Some(request.output_format),
            error: None,
            processing_time_ms: Some(started.elapsed().as_millis() as u64),
            channel: Some("volcano".to_string()),
            model: Some("volcano_tts".to_string()),
        })
    }
    
    async fn list_speakers(&self) -> Result<Vec<SpeakerInfo>, String> {
        Ok(vec![
            SpeakerInfo {
                id: "BV001_streaming".to_string(),
                name: "中文女声".to_string(),
                description: Some("温柔知性的中文女声".to_string()),
                gender: Some(Gender::Female),
                age: None,
                languages: vec!["zh-CN".to_string()],
                source: SpeakerSource::Cloud {
                    channel: "volcano".to_string(),
                },
                preview_url: None,
                tags: vec!["chinese".to_string(), "female".to_string()],
                created_at: None,
                updated_at: None,
            },
            SpeakerInfo {
                id: "BV002_streaming".to_string(),
                name: "中文男声".to_string(),
                description: Some("沉稳磁性的中文男声".to_string()),
                gender: Some(Gender::Male),
                age: None,
                languages: vec!["zh-CN".to_string()],
                source: SpeakerSource::Cloud {
                    channel: "volcano".to_string(),
                },
                preview_url: None,
                tags: vec!["chinese".to_string(), "male".to_string()],
                created_at: None,
                updated_at: None,
            },
            SpeakerInfo {
                id: "BV005_streaming".to_string(),
                name: "English Female".to_string(),
                description: Some("Natural English female voice".to_string()),
                gender: Some(Gender::Female),
                age: None,
                languages: vec!["en-US".to_string()],
                source: SpeakerSource::Cloud {
                    channel: "volcano".to_string(),
                },
                preview_url: None,
                tags: vec!["english".to_string(), "female".to_string()],
                created_at: None,
                updated_at: None,
            },
            SpeakerInfo {
                id: "BV006_streaming".to_string(),
                name: "English Male".to_string(),
                description: Some("Natural English male voice".to_string()),
                gender: Some(Gender::Male),
                age: None,
                languages: vec!["en-US".to_string()],
                source: SpeakerSource::Cloud {
                    channel: "volcano".to_string(),
                },
                preview_url: None,
                tags: vec!["english".to_string(), "male".to_string()],
                created_at: None,
                updated_at: None,
            },
        ])
    }
    
    async fn list_models(&self) -> Result<Vec<String>, String> {
        Ok(vec![
            "volcano_tts".to_string(),
            "volcano_tts_premium".to_string(),
        ])
    }
    
    fn config(&self) -> &CloudChannelConfig {
        &self.config
    }
    
    async fn health_check(&self) -> bool {
        !self.config.api_key.trim().is_empty()
            && self
                .config
                .api_secret
                .as_deref()
                .is_some_and(|value| !value.trim().is_empty())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::server::channels::CloudChannelType;
    
    #[test]
    fn test_speaker_mapping() {
        let config = CloudChannelConfig {
            name: "volcengine".to_string(),
            channel_type: CloudChannelType::Volcano,
            api_key: "test".to_string(),
            api_secret: Some("test".to_string()),
            app_id: None,
            base_url: None,
            models: vec![],
            default_model: None,
            timeout: 30,
            retries: 3,
        };
        let channel = VolcengineChannel::new(config).unwrap();
        
        assert_eq!(channel.map_speaker_to_voice("zh_female"), "BV001_streaming");
        assert_eq!(channel.map_speaker_to_voice("en_male"), "BV006_streaming");
    }
}
