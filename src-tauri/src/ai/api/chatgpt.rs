//! ChatGPT plan inference and model discovery.

use reqwest::{StatusCode, header::HeaderMap};
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;

use super::openai::OpenAiAdapter;
use super::{
    AiModelInfo, AiOutputContract, AiRequestBudget, AiRuntime, AiStructuredOutputMode, AiTask,
    MAX_MODELS_RESPONSE_BYTES, MAX_RESPONSE_BYTES, ProtocolAdapter, ProviderAttempt, network_error,
    read_response, redacted_diagnostic_value,
};
use crate::ai::{AiError, configuration::EffectiveAiConfiguration};

const RESPONSES: &str = "https://api.openai.com/v1/responses";
const MODELS: &str = "https://api.openai.com/v1/models";

fn validate(configuration: &EffectiveAiConfiguration) -> Result<&str, AiError> {
    configuration.validate_chatgpt_route()?;
    configuration
        .chat_gpt_account_id
        .as_deref()
        .filter(|id| !id.is_empty())
        .ok_or_else(|| AiError::new("chatGptSignInRequired"))
}

async fn token(runtime: &AiRuntime, account_id: &str) -> Result<String, AiError> {
    runtime
        .chatgpt
        .get()
        .ok_or_else(|| AiError::new("chatGptSignInRequired"))?
        .access_token(&runtime.client, account_id)
        .await
}

fn request_body(
    configuration: &EffectiveAiConfiguration,
    system: &str,
    user: &str,
    effort: Option<&str>,
    contract: &AiOutputContract,
    mode: Option<AiStructuredOutputMode>,
) -> Value {
    let mut body = json!({"model": configuration.model, "instructions": system, "input": [{"role": "user", "content": user}], "store": false, "stream": true});
    if let Some(effort) = effort {
        body["reasoning"] = json!({"effort": effort});
    }
    if let (AiOutputContract::JsonSchema { name, schema }, Some(mode)) = (contract, mode) {
        let format = match mode {
            AiStructuredOutputMode::JsonSchema => {
                Some(json!({"type": "json_schema", "name": name, "strict": true, "schema": schema}))
            }
            AiStructuredOutputMode::JsonObject => Some(json!({"type": "json_object"})),
            AiStructuredOutputMode::PromptOnly => None,
        };
        if let Some(format) = format {
            body["text"] = json!({"format": format});
        }
    }
    body
}

fn provider_error(status: StatusCode, headers: &HeaderMap, value: &Value) -> AiError {
    let code = value
        .pointer("/error/code")
        .or_else(|| value.pointer("/response/error/code"))
        .or_else(|| value.get("code"))
        .and_then(Value::as_str)
        .unwrap_or("");
    let mapped = match code {
        "subscription_sharing_usage_limit_exceeded" => "chatGptUsageLimit",
        "subscription_sharing_user_not_eligible" => "chatGptNotEligible",
        "subscription_sharing_unsupported_capability" => "chatGptUnsupportedCapability",
        "subscription_sharing_route_not_supported"
        | "chatpass_v2_scope_not_authorized"
        | "chatpass_v2_invalid_authorization_context" => "chatGptConfigurationInvalid",
        "subscription_sharing_invalid_user" => "chatGptSignInRequired",
        "subscription_sharing_usage_unavailable" | "subscription_sharing_user_unavailable" => {
            "chatGptUnavailable"
        }
        _ if status == StatusCode::UNAUTHORIZED => "chatGptSignInRequired",
        _ if status == StatusCode::TOO_MANY_REQUESTS => "chatGptUnavailable",
        _ if status == StatusCode::FORBIDDEN => "chatGptNotEligible",
        _ => "chatGptUnavailable",
    };
    let shape = if value.pointer("/response/error").is_some() {
        "response.error"
    } else if value.get("error").is_some() {
        "error"
    } else if value.get("detail").is_some() {
        "detail"
    } else {
        "other"
    };
    let mut detail = vec![format!("status={}; shape={shape}", status.as_u16())];
    for (label, value) in [
        ("code", Some(code)),
        (
            "param",
            value
                .pointer("/error/param")
                .or_else(|| value.pointer("/response/error/param"))
                .or_else(|| value.get("param"))
                .and_then(Value::as_str),
        ),
        (
            "request",
            headers
                .get("x-request-id")
                .or_else(|| headers.get("request-id"))
                .and_then(|v| v.to_str().ok()),
        ),
    ] {
        if let Some(value) = value.and_then(redacted_diagnostic_value) {
            detail.push(format!("{label}={value}"));
        }
    }
    let response = value.get("response").unwrap_or(value);
    AiError::with_detail(mapped, detail.join("; ")).with_provider_response(
        crate::ai::AiProviderResponseMetadata {
            usage: crate::ai::AiUsage {
                input_tokens: response
                    .pointer("/usage/input_tokens")
                    .and_then(Value::as_u64),
                output_tokens: response
                    .pointer("/usage/output_tokens")
                    .and_then(Value::as_u64),
                reasoning_tokens: response
                    .pointer("/usage/output_tokens_details/reasoning_tokens")
                    .and_then(Value::as_u64),
                cached_tokens: response
                    .pointer("/usage/input_tokens_details/cached_tokens")
                    .and_then(Value::as_u64),
                ..Default::default()
            },
            request_id: headers
                .get("x-request-id")
                .or_else(|| headers.get("request-id"))
                .and_then(|value| value.to_str().ok())
                .and_then(redacted_diagnostic_value),
            generation_id: response
                .get("id")
                .and_then(Value::as_str)
                .and_then(redacted_diagnostic_value),
            routed_provider: None,
            routed_model: response
                .get("model")
                .and_then(Value::as_str)
                .and_then(redacted_diagnostic_value),
            finish_reason: response
                .get("status")
                .and_then(Value::as_str)
                .and_then(redacted_diagnostic_value),
            response_bytes: serde_json::to_vec(value).map_or(0, |bytes| bytes.len()),
        },
    )
}

pub(crate) async fn catalogue(
    runtime: &AiRuntime,
    configuration: &EffectiveAiConfiguration,
) -> Result<Vec<AiModelInfo>, AiError> {
    let account = validate(configuration)?;
    let credential = token(runtime, account).await?;
    let response = runtime
        .client
        .get(MODELS)
        .bearer_auth(credential)
        .send()
        .await
        .map_err(network_error)?;
    let (status, headers, bytes) = read_response(response, MAX_MODELS_RESPONSE_BYTES).await?;
    let value: Value = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
    if !status.is_success() {
        return Err(provider_error(status, &headers, &value));
    }
    let models = parse_models(&value)?;
    if let Some(accounts) = runtime.chatgpt.get() {
        accounts.cache_catalogue(account, models.iter().map(|model| model.id.clone()).collect());
    }
    Ok(models)
}

fn parse_models(value: &Value) -> Result<Vec<AiModelInfo>, AiError> {
    let values = value
        .get("models")
        .and_then(Value::as_array)
        .ok_or_else(|| AiError::new("invalidResponse"))?;
    Ok(values
        .iter()
        .filter(|model| model.get("visibility").and_then(Value::as_str) == Some("list"))
        .filter_map(|model| {
            let id = model.get("slug")?.as_str()?.to_string();
            let name = model
                .get("display_name")
                .and_then(Value::as_str)
                .unwrap_or(&id)
                .to_string();
            Some(AiModelInfo {
                id,
                name,
                ..Default::default()
            })
        })
        .collect())
}

pub(crate) async fn send_request(
    runtime: &AiRuntime,
    configuration: &EffectiveAiConfiguration,
    system: &str,
    user: &str,
    effort: Option<&str>,
    task: AiTask,
    contract: &AiOutputContract,
    mode: Option<AiStructuredOutputMode>,
    budget: &mut AiRequestBudget,
    cancellation: Option<CancellationToken>,
) -> Result<ProviderAttempt, AiError> {
    let account = validate(configuration)?;
    if cancellation
        .as_ref()
        .is_some_and(CancellationToken::is_cancelled)
    {
        return Err(AiError::new("operationCancelled"));
    }
    let work = async {
        let accounts = runtime
            .chatgpt
            .get()
            .ok_or_else(|| AiError::new("chatGptSignInRequired"))?;
        let revision = accounts.session_revision(account).await?;
        if let Some(catalogue) = accounts.cached_catalogue(account) {
            if !catalogue.iter().any(|model| model == &configuration.model) {
                return Err(AiError::new("chatGptModelUnavailable"));
            }
        }
        let credential = token(runtime, account).await?;
        let body = request_body(configuration, system, user, effort, contract, mode);
        budget.charge(&body)?;
        let mut response = runtime
            .client
            .post(RESPONSES)
            .timeout(task.request_timeout())
            .bearer_auth(credential)
            .json(&body)
            .send()
            .await
            .map_err(network_error)?;
        let status = response.status();
        let headers = response.headers().clone();
        if !status.is_success() {
            let (_, _, bytes) = read_response(response, MAX_RESPONSE_BYTES).await?;
            let value = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
            if status == StatusCode::BAD_REQUEST
                && value.pointer("/error/code").and_then(Value::as_str)
                    == Some("subscription_sharing_unsupported_capability")
            {
                let param = value
                    .pointer("/error/param")
                    .and_then(Value::as_str)
                    .unwrap_or("");
                if effort.is_some() && param.starts_with("reasoning") {
                    return Ok(ProviderAttempt::EffortRejected);
                }
                if mode.is_some() && param.starts_with("text.format") {
                    return Ok(ProviderAttempt::StructuredOutputRejected);
                }
            }
            return Err(provider_error(status, &headers, &value));
        }
        let mut parser = EventParser {
            headers: headers.clone(),
            ..Default::default()
        };
        let read_stream = async {
            while let Some(chunk) = response.chunk().await.map_err(network_error)? {
                if let Some(value) = parser.push(&chunk)? {
                    let request_id = headers
                        .get("x-request-id")
                        .or_else(|| headers.get("request-id"))
                        .and_then(|v| v.to_str().ok())
                        .and_then(redacted_diagnostic_value);
                    if accounts.session_revision(account).await? != revision {
                        return Err(AiError::new("operationCancelled"));
                    }
                    let routed_model = value
                        .get("model")
                        .and_then(Value::as_str)
                        .map(str::to_string);
                    let mut result = OpenAiAdapter.parse_response(value, request_id, None)?;
                    result.routed_model = routed_model;
                    result.response_bytes = parser.total;
                    return Ok(ProviderAttempt::Completed(result));
                }
            }
            Err(AiError::new("invalidResponse"))
        };
        let monitor = async {
            loop {
                tokio::time::sleep(std::time::Duration::from_millis(250)).await;
                if accounts.session_revision(account).await? != revision {
                    return Err(AiError::new("operationCancelled"));
                }
            }
        };
        tokio::select! { result = read_stream => result, result = monitor => result }
    };
    let work = async {
        tokio::time::timeout(task.request_timeout(), work)
            .await
            .map_err(|_| AiError::new("timeout"))?
    };
    if let Some(cancellation) = cancellation {
        tokio::select! { result = work => result, _ = cancellation.cancelled() => Err(AiError::new("operationCancelled")) }
    } else {
        work.await
    }
}

#[derive(Default)]
struct EventParser {
    buffer: Vec<u8>,
    total: usize,
    headers: HeaderMap,
}
impl EventParser {
    fn push(&mut self, chunk: &[u8]) -> Result<Option<Value>, AiError> {
        self.total = self.total.saturating_add(chunk.len());
        if self.total > MAX_RESPONSE_BYTES {
            return Err(AiError::new("responseTooLarge"));
        }
        self.buffer.extend_from_slice(chunk);
        loop {
            let lf = self
                .buffer
                .windows(2)
                .position(|pair| pair == b"\n\n")
                .map(|end| (end, 2));
            let crlf = self
                .buffer
                .windows(4)
                .position(|pair| pair == b"\r\n\r\n")
                .map(|end| (end, 4));
            let boundary = match (lf, crlf) {
                (Some(left), Some(right)) => Some(if left.0 < right.0 { left } else { right }),
                (left, right) => left.or(right),
            };
            let Some((end, delimiter)) = boundary else {
                break;
            };
            let event: Vec<u8> = self.buffer.drain(..end + delimiter).collect();
            let text = std::str::from_utf8(&event).map_err(|_| AiError::new("invalidResponse"))?;
            let data = text
                .lines()
                .filter_map(|line| line.strip_prefix("data:").map(str::trim_start))
                .collect::<Vec<_>>()
                .join("\n");
            if data.is_empty() || data == "[DONE]" {
                continue;
            }
            let value: Value =
                serde_json::from_str(&data).map_err(|_| AiError::new("invalidResponse"))?;
            match value.get("type").and_then(Value::as_str) {
                Some("response.completed") => {
                    let response = value
                        .get("response")
                        .cloned()
                        .ok_or_else(|| AiError::new("invalidResponse"))?;
                    if response.get("status").and_then(Value::as_str) != Some("completed") {
                        return Err(AiError::new("invalidResponse"));
                    }
                    return Ok(Some(response));
                }
                Some("response.failed") | Some("error") => {
                    return Err(provider_error(StatusCode::OK, &self.headers, &value));
                }
                Some("response.incomplete") => return Err(AiError::new("invalidResponse")),
                _ => {}
            }
        }
        Ok(None)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ai::{AiApiStyle, AiAuthMode, AiProvider};

    fn configuration() -> EffectiveAiConfiguration {
        let mut configuration =
            crate::ai::providers::test_helpers::configuration(AiProvider::ChatGpt);
        configuration.endpoint = "https://api.openai.com/v1".into();
        configuration.api_style = AiApiStyle::Responses;
        configuration.request_path = "/responses".into();
        configuration.models_path = "/models".into();
        configuration.auth_mode = AiAuthMode::Bearer;
        configuration.auth_header = "Authorization".into();
        configuration.max_tokens_field.clear();
        configuration.chat_gpt_account_id = Some("account".into());
        configuration
    }

    #[test]
    fn plan_requests_use_only_supported_fields_and_preserve_structured_output() {
        let contract = AiOutputContract::JsonSchema {
            name: "regions",
            schema: json!({"type":"object"}),
        };
        let body = request_body(
            &configuration(),
            "instructions",
            "context",
            Some("medium"),
            &contract,
            Some(AiStructuredOutputMode::JsonSchema),
        );
        assert_eq!(body["input"], json!([{"role":"user","content":"context"}]));
        assert_eq!(body["store"], false);
        assert_eq!(body["stream"], true);
        assert_eq!(body["reasoning"]["effort"], "medium");
        assert_eq!(body["text"]["format"]["type"], "json_schema");
        assert_eq!(body.as_object().unwrap().len(), 7);
        assert!(body.get("max_output_tokens").is_none());
    }

    #[test]
    fn model_catalogue_retains_visibility_slugs_and_server_order() {
        let models = parse_models(&json!({"models":[{"slug":"z-model","display_name":"First","visibility":"list"},{"slug":"hidden","visibility":"hide"},{"slug":"a-model","display_name":"Second","visibility":"list"}]})).unwrap();
        assert_eq!(
            models
                .iter()
                .map(|model| model.id.as_str())
                .collect::<Vec<_>>(),
            ["z-model", "a-model"]
        );
        assert_eq!(models[0].name, "First");
        assert!(models[0].prompt_price.is_none());
    }

    #[test]
    fn fragmented_streams_accept_only_the_completed_response() {
        for newline in ["\n", "\r\n"] {
            let event = format!(
                "data: {{\"type\":\"response.output_text.delta\",\"delta\":\"partial\"}}{newline}{newline}data: {{\"type\":\"response.completed\",\"response\":{{\"status\":\"completed\",\"output_text\":\"finished\"}}}}{newline}{newline}"
            );
            let mut parser = EventParser::default();
            let mut completed = None;
            for byte in event.as_bytes() {
                if let Some(response) = parser.push(&[*byte]).unwrap() {
                    completed = Some(response);
                }
            }
            assert_eq!(completed.unwrap()["output_text"], "finished");
        }
        let mut parser = EventParser::default();
        assert!(
            parser
                .push(b"data: {\"type\":\"response.output_text.delta\",\"delta\":\"partial\"}\n\n")
                .unwrap()
                .is_none()
        );
        assert!(parser.push(b"data: [DONE]\n\n").unwrap().is_none());
    }

    #[test]
    fn mid_stream_limits_and_incomplete_responses_cannot_be_accepted() {
        let mut parser = EventParser::default();
        parser
            .push(b"data: {\"type\":\"response.output_text.delta\",\"delta\":\"partial\"}\n\n")
            .unwrap();
        let error = parser.push(b"data: {\"type\":\"response.failed\",\"response\":{\"error\":{\"code\":\"subscription_sharing_usage_limit_exceeded\"}}}\n\n").unwrap_err();
        assert_eq!(error.code, "chatGptUsageLimit");
        let mut parser = EventParser::default();
        assert!(
            parser
                .push(b"data: {\"type\":\"response.incomplete\"}\n\n")
                .is_err()
        );
        let mut parser = EventParser::default();
        assert_eq!(
            parser
                .push(&vec![b'x'; MAX_RESPONSE_BYTES + 1])
                .unwrap_err()
                .code,
            "responseTooLarge"
        );
    }

    #[tokio::test]
    async fn unsafe_destinations_and_cancelled_requests_never_access_credentials() {
        let runtime = AiRuntime::new().unwrap();
        let mut configuration = configuration();
        configuration.endpoint = "https://api.openai.com.attacker.test/v1".into();
        assert_eq!(
            catalogue(&runtime, &configuration).await.unwrap_err().code,
            "chatGptConfigurationInvalid"
        );
        configuration = self::configuration();
        let cancellation = CancellationToken::new();
        cancellation.cancel();
        let result = send_request(
            &runtime,
            &configuration,
            "instructions",
            "input",
            None,
            AiTask::Writing,
            &AiOutputContract::Text,
            None,
            &mut AiRequestBudget::new(),
            Some(cancellation),
        )
        .await;
        assert!(matches!(result, Err(error) if error.code == "operationCancelled"));
    }

    #[test]
    fn errors_preserve_codes_without_exposing_provider_messages() {
        let value = json!({"error":{"code":"subscription_sharing_usage_unavailable","param":"model","message":"private repository data"}});
        let error = provider_error(StatusCode::SERVICE_UNAVAILABLE, &HeaderMap::new(), &value);
        assert_eq!(error.code, "chatGptUnavailable");
        assert!(!error.detail.unwrap().contains("private"));
        let detail = json!({"detail":"private repository data"});
        assert_eq!(
            provider_error(StatusCode::FORBIDDEN, &HeaderMap::new(), &detail).code,
            "chatGptNotEligible"
        );
    }
}
