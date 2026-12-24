//! Tells whether a build is newer or older than another one, from their identifiers alone.

use std::cmp::Ordering;

use semver::Version;

/// Day of a `dev-<yyyymmdd>-<commit>` identifier, the format of the update manifest.
fn dev_build_day(build: &str) -> Option<&str> {
    let (day, commit) = build.strip_prefix("dev-")?.split_once('-')?;
    let valid = day.len() == 8
        && day.bytes().all(|byte| byte.is_ascii_digit())
        && !commit.is_empty()
        && commit.bytes().all(|byte| byte.is_ascii_hexdigit());
    valid.then_some(day)
}

/// Order of `candidate` relative to `current`, or `None` when the identifiers do not tell: two
/// commits of the same day, semantic versions that differ only in build metadata, different
/// formats or an unknown one.
pub(crate) fn compare(candidate: &str, current: &str) -> Option<Ordering> {
    if candidate == current {
        return Some(Ordering::Equal);
    }
    let order = match (dev_build_day(candidate), dev_build_day(current)) {
        (Some(candidate), Some(current)) => candidate.cmp(current),
        _ => Version::parse(candidate)
            .ok()?
            .cmp_precedence(&Version::parse(current).ok()?),
    };
    (order != Ordering::Equal).then_some(order)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn orders_dev_builds_by_day() {
        let (older, newer) = ("dev-20291231-fffffff", "dev-20300101-0000000");
        assert_eq!(compare(newer, older), Some(Ordering::Greater));
        assert_eq!(compare(older, newer), Some(Ordering::Less));
        assert_eq!(compare(older, older), Some(Ordering::Equal));
    }

    #[test]
    fn orders_semantic_versions_by_precedence() {
        let ascending = [
            "0.1.0-dev.9",
            "0.1.0-dev.10",
            "0.1.0-dev.20261120.3+abc1234",
            "0.1.0-dev.20261120.10+0000000",
            "0.1.0",
            "0.2.0-dev.1",
            "0.10.0",
        ];
        for pair in ascending.windows(2) {
            assert_eq!(compare(pair[1], pair[0]), Some(Ordering::Greater));
            assert_eq!(compare(pair[0], pair[1]), Some(Ordering::Less));
        }
    }

    #[test]
    fn does_not_guess_an_order_the_identifiers_do_not_give() {
        for (candidate, current) in [
            ("dev-20300102-0123457", "dev-20300102-0123456"),
            ("0.1.0+abc1234", "0.1.0+def5678"),
            ("dev-20300102-0123456", "0.1.0"),
            ("0.1.0", "dev-20300102-0123456"),
            ("dev-20300102-0123456", "local"),
            ("dev-20300102-0123456", "dev-2030010-0123456"),
            ("dev-20300102-0123456", "dev-20300101-"),
            ("0.1.0", "0.1"),
        ] {
            assert_eq!(compare(candidate, current), None, "{candidate} {current}");
        }
    }
}
