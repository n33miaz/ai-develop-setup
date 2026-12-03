//! Usage record of a call: tokens, estimated cost, provider alias and outcome, never any text.

use ads_contracts::{
    CommonTimestampV1, ContractError, RecordApiUsageV3, RecordApiUsageV3CostBasis,
    RecordApiUsageV3Fields, RecordApiUsageV3Model, RecordApiUsageV3Outcome,
    RecordApiUsageV3PriceVersion, RecordApiUsageV3SafeInteger, RecordApiUsageV3Version,
};

use crate::chat::TokenUsage;
use crate::config::ProviderConfig;

/// Build the record for a finished call. With no reported usage, the whole reservation is the
/// cost (`reserved`), so a provider that omits counts cannot make calls free.
pub fn usage_record(
    provider: &ProviderConfig,
    timestamp: &str,
    usage: Option<TokenUsage>,
    reserved_micro_usd: u64,
    outcome: RecordApiUsageV3Outcome,
) -> Result<RecordApiUsageV3, ContractError> {
    let zero = RecordApiUsageV3SafeInteger::new(0)?;
    let mut record = RecordApiUsageV3Fields {
        version: RecordApiUsageV3Version,
        ts: CommonTimestampV1::new(timestamp)?,
        provider_alias: provider.alias().clone(),
        model: RecordApiUsageV3Model::new(provider.model.clone())?,
        tokens_in: zero,
        tokens_out: zero,
        cost_estimate_micro_usd: RecordApiUsageV3SafeInteger::new(reserved_micro_usd)?,
        cost_basis: RecordApiUsageV3CostBasis::Reserved,
        price_version: RecordApiUsageV3PriceVersion::new(provider.price_version.clone())?,
        outcome,
    };
    if let Some(usage) = usage {
        report_usage(&mut record, provider, usage)?;
    }
    RecordApiUsageV3::new(record)
}

pub(crate) fn report_usage(
    record: &mut RecordApiUsageV3Fields,
    provider: &ProviderConfig,
    usage: TokenUsage,
) -> Result<(), ContractError> {
    let tokens_in = RecordApiUsageV3SafeInteger::new(usage.tokens_in)?;
    let tokens_out = RecordApiUsageV3SafeInteger::new(usage.tokens_out)?;
    let cost = RecordApiUsageV3SafeInteger::new(
        provider.cost_micro_usd(usage.tokens_in, usage.tokens_out),
    )?;

    record.tokens_in = tokens_in;
    record.tokens_out = tokens_out;
    record.cost_estimate_micro_usd = cost;
    record.cost_basis = RecordApiUsageV3CostBasis::Reported;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ApiConfig;

    const CONFIG: &str = r#"
[providers.provider-a]
base_url = "https://api.example.com/v1/"
model = "model-x"
input_usd_per_mtok = 2.0
output_usd_per_mtok = 8.0
price_version = "prices-2030-01-01"
"#;

    #[test]
    fn usage_record_accepts_reserved_cost_at_safe_limit() {
        let cfg = ApiConfig::from_toml(CONFIG).expect("valid config");
        let provider = cfg.providers().next().expect("one provider");
        let max = 9_007_199_254_740_991;
        assert!(
            usage_record(
                provider,
                "2030-01-01T00:00:00Z",
                None,
                max,
                RecordApiUsageV3Outcome::SucceededReserved,
            )
            .is_ok()
        );
    }

    #[test]
    fn usage_record_rejects_reported_cost_above_safe_integer() {
        let cfg = ApiConfig::from_toml(CONFIG).expect("valid config");
        let provider = cfg.providers().next().expect("one provider");
        let usage = TokenUsage {
            tokens_in: u64::MAX,
            tokens_out: u64::MAX,
        };
        assert!(
            usage_record(
                provider,
                "2030-01-01T00:00:00Z",
                Some(usage),
                0,
                RecordApiUsageV3Outcome::SucceededReported,
            )
            .is_err()
        );
    }

    #[test]
    fn usage_record_rejects_reserved_cost_above_safe_integer() {
        let cfg = ApiConfig::from_toml(CONFIG).expect("valid config");
        let provider = cfg.providers().next().expect("one provider");

        let err = usage_record(
            provider,
            "2030-01-01T00:00:00Z",
            None,
            u64::MAX,
            RecordApiUsageV3Outcome::SucceededReserved,
        )
        .unwrap_err();
        assert_eq!(err, RecordApiUsageV3SafeInteger::new(u64::MAX).unwrap_err());
    }
}
