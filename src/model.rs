use jiff::SignedDuration;
use jiff::Timestamp;
use serde::Deserialize;
use serde::Serialize;

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum SourceType {
    Sh,
    Cmd,
}

/// Everything hemli knows about a cached secret except its value. Stored
/// unencrypted, so it survives losing the key.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SecretMeta {
    pub created_at: Timestamp,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source_command: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source_type: Option<SourceType>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ttl_seconds: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub expires_at: Option<Timestamp>,
}

impl SecretMeta {
    pub fn new(
        source_command: Option<String>,
        source_type: Option<SourceType>,
        ttl_seconds: Option<i64>,
    ) -> Self {
        let mut meta = Self {
            created_at: Timestamp::now(),
            source_command,
            source_type,
            ttl_seconds,
            expires_at: None,
        };
        meta.recalculate_expires_at();
        meta
    }

    pub fn is_expired(&self) -> bool {
        match self.expires_at {
            Some(exp) => Timestamp::now() > exp,
            None => false,
        }
    }

    pub fn recalculate_expires_at(&mut self) {
        self.expires_at = self.ttl_seconds.map(|ttl| {
            self.created_at
                .checked_add(SignedDuration::from_secs(ttl))
                .unwrap()
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrip_serialization() {
        let meta = SecretMeta::new(Some("echo hi".into()), Some(SourceType::Sh), Some(3600));
        let json = serde_json::to_string(&meta).unwrap();
        let deserialized: SecretMeta = serde_json::from_str(&json).unwrap();
        assert_eq!(deserialized, meta);
        assert!(deserialized.expires_at.is_some());
    }

    #[test]
    fn no_ttl_never_expires() {
        let meta = SecretMeta::new(None, None, None);
        assert!(!meta.is_expired());
        assert!(meta.expires_at.is_none());
        assert!(meta.ttl_seconds.is_none());
    }

    #[test]
    fn future_ttl_not_expired() {
        let meta = SecretMeta::new(None, None, Some(3600));
        assert!(!meta.is_expired());
    }

    #[test]
    fn past_ttl_is_expired() {
        let mut meta = SecretMeta::new(None, None, Some(60));
        // Backdate the secret so it appears expired
        meta.created_at = Timestamp::now()
            .checked_add(SignedDuration::from_secs(-120))
            .unwrap();
        meta.recalculate_expires_at();
        assert!(meta.is_expired());
    }

    #[test]
    fn optional_fields_omitted_in_json() {
        let meta = SecretMeta::new(None, None, None);
        let json = serde_json::to_string(&meta).unwrap();
        assert!(!json.contains("source_command"));
        assert!(!json.contains("source_type"));
        assert!(!json.contains("ttl_seconds"));
        assert!(!json.contains("expires_at"));
    }

    #[test]
    fn deserialize_from_known_json() {
        let json = r#"{
            "created_at": "2025-01-15T10:30:00Z",
            "source_command": "gcloud secrets versions access latest",
            "source_type": "sh",
            "ttl_seconds": 3600,
            "expires_at": "2025-01-15T11:30:00Z"
        }"#;
        let meta: SecretMeta = serde_json::from_str(json).unwrap();
        assert_eq!(
            meta.source_command.as_deref(),
            Some("gcloud secrets versions access latest")
        );
        assert_eq!(meta.source_type, Some(SourceType::Sh));
        assert_eq!(meta.ttl_seconds, Some(3600));
        assert!(meta.expires_at.is_some());
    }

    #[test]
    fn recalculate_expires_at_with_new_ttl() {
        let mut meta = SecretMeta::new(None, None, Some(60));
        let original_created_at = meta.created_at;
        meta.ttl_seconds = Some(7200);
        meta.recalculate_expires_at();
        assert_eq!(meta.created_at, original_created_at);
        let expected = original_created_at
            .checked_add(SignedDuration::from_secs(7200))
            .unwrap();
        assert_eq!(meta.expires_at, Some(expected));
    }

    #[test]
    fn recalculate_expires_at_clears_when_no_ttl() {
        let mut meta = SecretMeta::new(None, None, Some(60));
        assert!(meta.expires_at.is_some());
        meta.ttl_seconds = None;
        meta.recalculate_expires_at();
        assert!(meta.expires_at.is_none());
    }

    #[test]
    fn source_type_cmd_serde() {
        let meta = SecretMeta::new(Some("my-cmd arg1".into()), Some(SourceType::Cmd), None);
        let json = serde_json::to_string(&meta).unwrap();
        assert!(json.contains(r#""source_type":"cmd""#));
        let deserialized: SecretMeta = serde_json::from_str(&json).unwrap();
        assert_eq!(deserialized.source_type, Some(SourceType::Cmd));
    }
}
