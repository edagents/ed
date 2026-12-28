//! The Pulse switch the Swift package calls reaches `onde`. One test in its own
//! process, because the setting is process-wide.

#![allow(deprecated)]

use std::path::Path;

use ed_agent::pulse::PulseClient;
use ed_agent_ffi::{flush_pulse, set_pulse_data_dir, set_pulse_key, set_pulse_sending};
use smbcloud_gresiq_sdk::Environment;

fn record() {
    if let Some(client) = PulseClient::new(Environment::Dev, String::new(), None, None) {
        client.record_inference(
            "owner/name".into(),
            String::new(),
            40,
            Some(7),
            "success".into(),
        );
    }
    flush_pulse();
}

/// Every byte in the queue directory, so the test does not depend on its layout.
fn queued(dir: &Path) -> String {
    let mut all = String::new();
    for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        if entry.path().is_dir() {
            all += &queued(&entry.path());
        } else {
            all += &String::from_utf8_lossy(&std::fs::read(entry.path()).unwrap());
        }
    }
    all
}

#[test]
fn turning_pulse_off_stops_and_clears_the_reports() {
    // Nothing listens here, so no report leaves the machine.
    std::env::set_var("ONDE_PULSE_URL", "http://127.0.0.1:9");
    let dir = std::env::temp_dir().join(format!("ed-pulse-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();

    set_pulse_sending(true);
    set_pulse_key(None);
    set_pulse_data_dir(dir.to_string_lossy().into_owned());
    record();
    assert!(queued(&dir).contains("owner/name"), "a reply is queued");

    set_pulse_sending(false);
    assert!(!queued(&dir).contains("owner/name"), "the queue is deleted");
    record();
    assert!(
        !queued(&dir).contains("owner/name"),
        "nothing new is queued"
    );

    std::fs::remove_dir_all(&dir).unwrap();
}
