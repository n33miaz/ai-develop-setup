use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};

use ads_adapter_api::{
    ApiConfig, CallError, ChatRequest, Message, PreparedRequest, Role, Transport, TransportError,
    TransportResponse, run_call,
};
use ads_core::spend::{Month, SpendGuard};

const README: &str = include_str!("../README.md");

fn documented_config() -> ApiConfig {
    let section = README
        .split_once("## DeepSeek pelo OpenRouter")
        .expect("section")
        .1;
    let block = section.split_once("```toml\n").expect("example").1;
    let daemon = block.split_once("```").expect("end of example").0;
    let adapter = daemon
        .replace("[api_adapter]\n", "")
        .replace("[api_adapter.providers.", "[providers.");
    ApiConfig::from_toml(&adapter).expect("documented example is valid")
}

struct Gone(AtomicUsize);

impl Transport for Gone {
    fn send(&self, _: &PreparedRequest) -> Result<TransportResponse, TransportError> {
        self.0.fetch_add(1, Ordering::SeqCst);
        Ok(TransportResponse {
            status: 404,
            body: Vec::new(),
        })
    }
}

#[test]
fn documented_deepseek_entry_uses_only_the_free_route() {
    let config = documented_config();
    assert!(config.enabled());
    assert_eq!(config.monthly_cap_micro_usd(), Some(1_000_000));
    assert_eq!(config.providers().count(), 1);
    let provider = config.provider("openrouter").expect("provider");
    assert_eq!(
        provider.url,
        "https://openrouter.ai/api/v1/chat/completions"
    );
    assert_eq!(provider.model, "deepseek/deepseek-v4-flash-0731:free");
    assert_eq!(provider.key_header, "Authorization");
    assert_eq!(provider.key_prefix, "Bearer ");
    assert_eq!(provider.key_handle().reference(), "openrouter/default");
    assert_eq!(provider.input_micro_usd_per_mtok, 0);
    assert_eq!(provider.output_micro_usd_per_mtok, 0);
}

#[test]
fn documented_deepseek_entry_fails_closed_when_the_model_is_gone() {
    let config = documented_config();
    let provider = config.provider("openrouter").expect("provider");
    let month = Month::new(2030, 1).expect("month");
    let guard = Mutex::new(SpendGuard::new(&config, month, 0));
    let transport = Gone(AtomicUsize::new(0));
    let request = ChatRequest {
        messages: vec![Message {
            role: Role::User,
            content: "hello".to_owned(),
        }],
        max_tokens: None,
        temperature: None,
    };

    let outcome = run_call(
        &transport,
        &guard,
        provider,
        &request,
        month,
        "2030-01-02T03:04:05Z",
    );

    assert_eq!(outcome.result, Err(CallError::Status(404)));
    assert_eq!(transport.0.load(Ordering::SeqCst), 1);
    assert_eq!(outcome.spent_micro_usd, 0);
}
