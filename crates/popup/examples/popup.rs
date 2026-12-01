//! Opens the popup on its own, with stand-in data:
//! `cargo run -p fabrial-popup --example popup -- [seconds]`.

use std::time::Duration;

fn main() -> anyhow::Result<()> {
    let close_after = std::env::args()
        .nth(1)
        .map(|s| s.parse().map(Duration::from_secs_f32))
        .transpose()?;
    fabrial_popup::run(fabrial_popup::Options { close_after })
}
