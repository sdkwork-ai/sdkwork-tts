//! Aliyun (Alibaba Cloud) TTS channel implementation.
//!
//! Uses the sdkwork-open-libs NLS clients: `CreateToken` against NLS Meta,
//! followed by a POST to the NLS RESTful streaming synthesis endpoint.

use std::sync::Arc;
use std::time::{Duration, Instant};

use async_trait::async_trait;
use base64::engine::general_purpose::STANDARD;
use base64::Engine as _;
use sdkwork_open_aliyun::tts::{
    AliyunNlsSynthesisRequest, AliyunNlsTokenClient, AliyunNlsTtsClient,
    NLS_TTS_DEFAULT_SAMPLE_RATE, NLS_TTS_DEFAULT_VOICE,
};
use sdkwork_open_aliyun::AliyunCredentials;
use sdkwork_open_core::transport::{HttpTransport, ReqwestTransport};

use crate::server::channels::traits::{CloudChannel, CloudChannelConfig, CloudChannelType};
use crate::server::types::{
    AudioFormat, SpeakerInfo, SynthesisRequest, SynthesisResponse, SynthesisStatus,
};

/// Aliyun TTS channel.
pub struct AliyunChannel {
    config: CloudChannelConfig,
    token_client: AliyunNlsTokenClient,
    tts_client: AliyunNlsTtsClient,
}

impl AliyunChannel {
    /// Creates a channel from its configuration.
    ///
    /// `api_key` is the AccessKey ID, `api_secret` is the AccessKey secret,
    /// `app_id` is the NLS project appkey, and `base_url` optionally overrides
    /// the NLS TTS gateway endpoint.
    pub fn new(config: CloudChannelConfig) -> Result<Self, String> {
        let transport: Arc<dyn HttpTransport> = Arc::new(
            ReqwestTransport::new(Duration::from_secs(config.timeout.max(1)))
                .map_err(|error| format!("Failed to create HTTP client: {error}"))?,
        );
        let credentials = AliyunCredentials::new(
            config.api_key.clone(),
            config.api_secret.clone().unwrap_or_default(),
        );
        let token_client = AliyunNlsTokenClient::new(credentials, transport.clone());
        let mut tts_client = AliyunNlsTtsClient::new(transport);
        if let Some(base_url) = config
            .base_url
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty())
        {
            tts_client = tts_client.with_endpoint(base_url);
        }
        Ok(Self {
            config,
            token_client,
            tts_client,
        })
    }

    fn appkey(&self) -> Result<&str, String> {
        self.config
            .app_id
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .ok_or_else(|| "Aliyun TTS channel requires app_id (NLS project appkey)".to_string())
    }
}

fn nls_format(format: AudioFormat) -> Option<&'static str> {
    match format {
        AudioFormat::Wav => Some("wav"),
        AudioFormat::Mp3 => Some("mp3"),
        AudioFormat::Opus => Some("opus"),
        AudioFormat::Flac | AudioFormat::Aac => None,
    }
}

fn nls_volume_db(volume_db: f32) -> i32 {
    if !volume_db.is_finite() {
        return 50;
    }
    (50.0 * 10f32.powf(volume_db / 20.0))
        .round()
        .clamp(0.0, 100.0) as i32
}

fn nls_speech_rate(speed: f32) -> i32 {
    if !speed.is_finite() || speed <= 0.0 {
        return 0;
    }
    ((speed - 1.0) * 500.0).round().clamp(-500.0, 500.0) as i32
}

fn nls_pitch_rate(pitch: f32) -> i32 {
    if !pitch.is_finite() {
        return 0;
    }
    (pitch * 100.0).round().clamp(-500.0, 500.0) as i32
}

#[async_trait]
impl CloudChannel for AliyunChannel {
    fn name(&self) -> &str {
        &self.config.name
    }

    fn channel_type(&self) -> CloudChannelType {
        CloudChannelType::Aliyun
    }

    async fn synthesize(&self, request: &SynthesisRequest) -> Result<SynthesisResponse, String> {
        if request.text.trim().is_empty() {
            return Err("Aliyun TTS synthesis text is required".to_string());
        }
        let format = nls_format(request.output_format).ok_or_else(|| {
            "Aliyun TTS supports wav, mp3, and opus output formats".to_string()
        })?;
        let appkey = self.appkey()?;
        let token = self
            .token_client
            .create_token()
            .await
            .map_err(|error| format!("Aliyun TTS token request failed: {error}"))?;
        let voice = if request.speaker.trim().is_empty() {
            NLS_TTS_DEFAULT_VOICE.to_string()
        } else {
            request.speaker.clone()
        };
        let mut nls_request =
            AliyunNlsSynthesisRequest::new(appkey, token.id, request.text.clone());
        nls_request.format = format.to_string();
        nls_request.sample_rate = NLS_TTS_DEFAULT_SAMPLE_RATE;
        nls_request.voice = voice;
        nls_request.volume = nls_volume_db(request.parameters.volume);
        nls_request.speech_rate = nls_speech_rate(request.parameters.speed);
        nls_request.pitch_rate = nls_pitch_rate(request.parameters.pitch);
        let started = Instant::now();
        let audio = self
            .tts_client
            .synthesize(&nls_request)
            .await
            .map_err(|error| format!("Aliyun TTS synthesis failed: {error}"))?;
        let processing_time_ms = started.elapsed().as_millis() as u64;
        Ok(SynthesisResponse {
            request_id: uuid::Uuid::new_v4().to_string(),
            status: SynthesisStatus::Success,
            audio: Some(STANDARD.encode(audio)),
            audio_url: None,
            duration: None,
            sample_rate: Some(nls_request.sample_rate),
            format: Some(request.output_format),
            error: None,
            processing_time_ms: Some(processing_time_ms),
            channel: Some("aliyun".to_string()),
            model: request.model.clone(),
        })
    }

    async fn list_speakers(&self) -> Result<Vec<SpeakerInfo>, String> {
        Ok(vec![
            SpeakerInfo {
                id: "xiaoyun".to_string(),
                name: "小云".to_string(),
                description: Some("阿里云标准女声".to_string()),
                gender: Some(crate::server::types::Gender::Female),
                age: Some(crate::server::types::AgeRange::Adult),
                languages: vec!["zh".to_string()],
                source: crate::server::types::SpeakerSource::Cloud {
                    channel: "aliyun".to_string(),
                },
                preview_url: None,
                tags: vec!["standard".to_string()],
                created_at: None,
                updated_at: None,
            },
            SpeakerInfo {
                id: "aixia".to_string(),
                name: "艾夏".to_string(),
                description: Some("阿里云标准男声".to_string()),
                gender: Some(crate::server::types::Gender::Male),
                age: Some(crate::server::types::AgeRange::Adult),
                languages: vec!["zh".to_string()],
                source: crate::server::types::SpeakerSource::Cloud {
                    channel: "aliyun".to_string(),
                },
                preview_url: None,
                tags: vec!["standard".to_string()],
                created_at: None,
                updated_at: None,
            },
        ])
    }

    async fn list_models(&self) -> Result<Vec<String>, String> {
        Ok(self.config.models.clone())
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
            && self.appkey().is_ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::server::types::SynthesisParameters;

    fn sample_request(format: AudioFormat) -> SynthesisRequest {
        SynthesisRequest {
            text: "hello".to_string(),
            speaker: "xiaoyun".to_string(),
            channel: Some("aliyun".to_string()),
            model: None,
            language: Some("zh".to_string()),
            parameters: SynthesisParameters::default(),
            voice_design: None,
            voice_clone: None,
            output_format: format,
            streaming: false,
        }
    }

    #[test]
    fn maps_audio_formats_and_control_values() {
        assert_eq!(nls_format(AudioFormat::Wav), Some("wav"));
        assert_eq!(nls_format(AudioFormat::Mp3), Some("mp3"));
        assert_eq!(nls_format(AudioFormat::Opus), Some("opus"));
        assert_eq!(nls_format(AudioFormat::Flac), None);
        assert_eq!(nls_format(AudioFormat::Aac), None);
        assert_eq!(nls_volume_db(0.0), 50);
        assert_eq!(nls_volume_db(6.0), 100);
        assert_eq!(nls_volume_db(-20.0), 5);
        assert_eq!(nls_speech_rate(1.0), 0);
        assert_eq!(nls_speech_rate(1.5), 250);
        assert_eq!(nls_speech_rate(2.0), 500);
        assert_eq!(nls_pitch_rate(1.0), 100);
        assert_eq!(nls_pitch_rate(-10.0), -500);
    }

    #[tokio::test]
    async fn requires_nls_appkey_before_synthesis() {
        let channel = AliyunChannel::new(CloudChannelConfig {
            name: "aliyun".to_string(),
            api_key: "id".to_string(),
            api_secret: Some("secret".to_string()),
            ..CloudChannelConfig::default()
        })
        .expect("channel");
        assert!(!channel.health_check().await);
        let error = channel
            .synthesize(&sample_request(AudioFormat::Wav))
            .await
            .expect_err("missing appkey");
        assert!(error.contains("app_id"));
    }

    #[tokio::test]
    async fn rejects_unsupported_output_formats() {
        let channel = AliyunChannel::new(CloudChannelConfig {
            name: "aliyun".to_string(),
            api_key: "id".to_string(),
            api_secret: Some("secret".to_string()),
            app_id: Some("appkey".to_string()),
            ..CloudChannelConfig::default()
        })
        .expect("channel");
        let error = channel
            .synthesize(&sample_request(AudioFormat::Flac))
            .await
            .expect_err("unsupported format");
        assert!(error.contains("wav, mp3, and opus"));
    }
}
