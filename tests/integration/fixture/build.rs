//! Sleeps for `DEMO_SLEEP` seconds, so a scenario can hold a build open and
//! with it Cargo's lock on the target directory.

use std::env;
use std::thread;
use std::time::Duration;

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-env-changed=DEMO_SLEEP");
    let seconds = env::var("DEMO_SLEEP")
        .ok()
        .and_then(|value| value.parse().ok())
        .unwrap_or(0);
    thread::sleep(Duration::from_secs(seconds));
}
