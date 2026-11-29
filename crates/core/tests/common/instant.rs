#[path = "../../src/test_timestamp.rs"]
mod test_timestamp;
#[allow(dead_code)]
#[path = "../../src/timestamp.rs"]
mod timestamp;

pub use test_timestamp::is_before;
