//! How long the tool waits for one hook when the store is large, against a process that does
//! nothing. Each start is this test program running `helper`, so that the key can come from a
//! test entry of the vault instead of the one of the product.

mod support;

use std::env;
use std::io::Write;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use ads_core::memory_layers::CaptureEvent;
use ads_core::vault::{Secret, SecretName, Vault};
use ads_memory::store::{Filter, Record};
use ads_memory_cli::hook::{Outcome, Setup, record};
use support::*;

const HELPER: &str = "ADS_MEMORY_TEST_LATENCY";
const HOME: &str = "ADS_MEMORY_TEST_LATENCY_HOME";
const RUN: u128 = 0x6d65_6d6f_7279;

/// A number from the environment, or its default.
fn parameter(name: &str, default: u64) -> u64 {
    env::var(name).map_or(default, |value| value.parse().unwrap())
}

#[cfg(windows)]
fn vault(run: u128) -> impl Vault {
    ads_adapter_vault::TestVault::new(run)
}

#[cfg(not(windows))]
fn vault(_: u128) -> impl Vault {
    let vault = FakeVault::default();
    *vault.key.lock().unwrap() = Some(vec![7; 32]);
    vault
}

#[test]
fn helper() {
    // An empty process, or the helper run as an ordinary test, does nothing.
    if env::var(HELPER).is_ok_and(|kind| kind == "hook") {
        let home = env::var_os(HOME).unwrap();
        let run = env::var("ADS_MEMORY_TEST_LATENCY_RUN").unwrap();
        let setup = Setup {
            home: home.as_ref(),
            vault: &vault(run.parse().unwrap()),
        };
        let outcome = record(&setup, "claude", &mut std::io::stdin().lock());
        assert_eq!(outcome, Outcome::Stored);
    }
}

fn start(kind: &str, fixture: &Fixture, run: u128, payload: &str) -> Duration {
    let mut command = Command::new(env::current_exe().unwrap());
    command
        .args(["--exact", "helper", "--test-threads", "1"])
        .env(HELPER, kind)
        .env(HOME, &fixture.home)
        .env("ADS_MEMORY_TEST_LATENCY_RUN", run.to_string())
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    let started = Instant::now();
    let mut child = command.spawn().unwrap();
    // The empty process may end before it is written to.
    let _ = child.stdin.take().unwrap().write_all(payload.as_bytes());
    let status = child.wait().unwrap();
    let elapsed = started.elapsed();
    assert!(status.success());
    elapsed
}

fn percentile(times: &mut [Duration], percent: usize) -> u128 {
    times.sort_unstable();
    times[(times.len() * percent).div_ceil(100) - 1].as_millis()
}

#[test]
fn a_hook_is_quick_with_a_large_store() {
    let events = parameter("ADS_HOOK_LATENCY_EVENTS", 50_000);
    let starts = parameter("ADS_HOOK_LATENCY_STARTS", 200);
    let limit = parameter("ADS_HOOK_LATENCY_P95_MS", 1000);

    let run = RUN << 64 | u128::from(std::process::id());
    let vault = vault(run);
    let key = Secret::new(vec![7; 32]).unwrap();
    vault.store(SecretName::MemoryKey, &key).unwrap();
    let fixture = Fixture::new(ISOLATION);
    *fixture.vault.key.lock().unwrap() = Some(vec![7; 32]);
    let mut store = fixture.store();
    for first in (0..events).step_by(5000) {
        let batch: Vec<Record> = (first..events.min(first + 5000))
            .map(|n| Record {
                id: format!("event-{n}"),
                session: format!("session-{}", n / 100),
                tool: "claude".into(),
                kind: CaptureEvent::Tool,
                time_ms: n as i64,
                imported: false,
                folder: Some(FOLDER.into()),
                title: "Bash".into(),
                body: "synthetic ".repeat(20),
            })
            .collect();
        store.write(&batch).unwrap();
    }
    drop(store);

    let payload = prompt(FOLDER, "synthetic prompt");
    // Taken in turns, so that a slow moment of the machine reaches both.
    let (mut hook, mut empty) = (Vec::new(), Vec::new());
    for _ in 0..starts {
        empty.push(start("empty", &fixture, run, &payload));
        hook.push(start("hook", &fixture, run, &payload));
    }
    let stored = fixture.store().count(&Filter::default()).unwrap();
    assert_eq!(stored, events + starts);

    let p95 = percentile(&mut hook, 95);
    let report = format!(
        "hook latency on {}: {starts} starts, {events} events; hook p50 {} ms, p95 {p95} ms; empty process p50 {} ms, p95 {} ms; limit {limit} ms\n",
        env::consts::OS,
        percentile(&mut hook, 50),
        percentile(&mut empty, 50),
        percentile(&mut empty, 95),
    );
    // Written past the capture of the test harness, so that the job log always has it.
    std::io::stderr().write_all(report.as_bytes()).unwrap();
    assert!(p95 <= u128::from(limit), "{report}");
}
