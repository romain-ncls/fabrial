//! Opens the popup for the fabrial named "fabrial" (or the one given):
//! `cargo run -p fabrial-popup --example popup -- [name] [seconds]`.

use std::time::Duration;

fn main() -> anyhow::Result<()> {
    let mut args = std::env::args().skip(1);
    let name = args
        .next()
        .unwrap_or_else(|| fabrial_core::wire::DEFAULT_NAME.into());
    let close_after = args
        .next()
        .map(|s| s.parse().map(Duration::from_secs_f32))
        .transpose()?;
    fabrial_popup::run(fabrial_popup::Options {
        name,
        at: None,
        close_after,
        start: Default::default(),
    })
}
