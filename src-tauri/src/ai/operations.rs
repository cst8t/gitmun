use std::collections::HashMap;
use std::sync::Mutex;

use tokio_util::sync::CancellationToken;

use super::AiError;

#[derive(Default)]
pub(crate) struct AiOperationRegistry {
    operations: Mutex<HashMap<String, AiOperation>>,
}

struct AiOperation {
    cancellation: CancellationToken,
    chatgpt_profile: Option<String>,
}

impl AiOperationRegistry {
    pub fn begin(&self, operation_id: &str) -> Result<CancellationToken, AiError> {
        if operation_id.is_empty()
            || operation_id.len() > 128
            || !operation_id.chars().all(|character| {
                character.is_ascii_alphanumeric() || matches!(character, '-' | '_')
            })
        {
            return Err(AiError::new("invalidOperationId"));
        }
        let mut operations = self
            .operations
            .lock()
            .map_err(|_| AiError::new("operationUnavailable"))?;
        if operations.contains_key(operation_id) {
            return Err(AiError::new("operationAlreadyActive"));
        }
        let cancellation = CancellationToken::new();
        operations.insert(
            operation_id.to_string(),
            AiOperation {
                cancellation: cancellation.clone(),
                chatgpt_profile: None,
            },
        );
        Ok(cancellation)
    }

    pub fn cancel(&self, operation_id: &str) -> Result<(), AiError> {
        let operations = self
            .operations
            .lock()
            .map_err(|_| AiError::new("operationUnavailable"))?;
        operations
            .get(operation_id)
            .ok_or_else(|| AiError::new("operationNotFound"))?
            .cancellation
            .cancel();
        Ok(())
    }

    pub fn attach_profile(&self, operation_id: &str, profile_id: &str) -> Result<(), AiError> {
        let mut operations = self
            .operations
            .lock()
            .map_err(|_| AiError::new("operationUnavailable"))?;
        operations
            .get_mut(operation_id)
            .ok_or_else(|| AiError::new("operationNotFound"))?
            .chatgpt_profile = Some(profile_id.to_string());
        Ok(())
    }

    pub fn cancel_profile(&self, profile_id: &str) -> Result<(), AiError> {
        let operations = self
            .operations
            .lock()
            .map_err(|_| AiError::new("operationUnavailable"))?;
        for operation in operations
            .values()
            .filter(|operation| operation.chatgpt_profile.as_deref() == Some(profile_id))
        {
            operation.cancellation.cancel();
        }
        Ok(())
    }

    pub fn finish(&self, operation_id: &str) {
        if let Ok(mut operations) = self.operations.lock() {
            operations.remove(operation_id);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn profile_cancellation_only_stops_active_operations_for_that_profile() {
        let registry = AiOperationRegistry::default();
        let first = registry.begin("first").unwrap();
        let second = registry.begin("second").unwrap();
        let other = registry.begin("other").unwrap();
        let unattached = registry.begin("unattached").unwrap();
        let finished = registry.begin("finished").unwrap();
        registry.attach_profile("first", "profile").unwrap();
        registry.attach_profile("second", "profile").unwrap();
        registry.attach_profile("other", "other-profile").unwrap();
        registry.attach_profile("finished", "profile").unwrap();
        registry.finish("finished");
        assert_eq!(
            registry
                .attach_profile("finished", "profile")
                .unwrap_err()
                .code,
            "operationNotFound"
        );
        registry.cancel_profile("missing").unwrap();
        registry.cancel_profile("profile").unwrap();
        assert!(first.is_cancelled() && second.is_cancelled());
        assert!(!other.is_cancelled() && !unattached.is_cancelled() && !finished.is_cancelled());
    }
}
