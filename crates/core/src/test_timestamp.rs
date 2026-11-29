//! Shared by the test device registries of `ads-core`.

use ads_contracts::CommonTimestampV1;

use super::timestamp::instant_key;

/// Whether `at` is strictly earlier than `limit`: at the limit itself the change already holds.
pub fn is_before(at: &CommonTimestampV1, limit: &str) -> bool {
    let limit = CommonTimestampV1::new(limit).unwrap();
    key(at) < key(&limit)
}

fn key(ts: &CommonTimestampV1) -> (&str, u32) {
    instant_key(ts.as_str()).expect("validated timestamp")
}
