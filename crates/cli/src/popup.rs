//! `fabrial popup`: the window a click on the tray icon opens. The service
//! starts it; run by hand, it opens the same way.

use fabrial_popup::{Start, Tab};

#[derive(clap::Args)]
pub struct Args {
    /// The fabrial to show, by name (`fabrial run --name`).
    #[arg(long, default_value = fabrial_core::wire::DEFAULT_NAME)]
    name: String,
    /// Where the tray icon was clicked, as X,Y on the screen; 0,0 when the
    /// panel doesn't say.
    #[arg(long, value_parser = parse_point, value_name = "X,Y")]
    at: Option<(i32, i32)>,
    /// For tests: close after this many seconds.
    #[arg(long, hide = true, value_name = "SECONDS")]
    close_after: Option<f32>,
    /// For tests: open on this tab (live, chain, settings).
    #[arg(long, hide = true, value_parser = parse_tab, default_value = "live")]
    tab: Tab,
    /// For tests: open with the details shown.
    #[arg(long, hide = true)]
    details: bool,
}

pub fn run(a: Args) -> anyhow::Result<()> {
    // Read here, not asked of the service, so the tabs open in their place.
    let tabs = crate::settings::load(&a.name).tabs.unwrap_or_default();
    fabrial_popup::run(fabrial_popup::Options {
        name: a.name,
        at: a.at.filter(|&p| p != (0, 0)),
        close_after: a.close_after.map(std::time::Duration::from_secs_f32),
        start: Start {
            tab: a.tab,
            details: a.details,
            tabs,
        },
    })
}

fn parse_point(s: &str) -> Result<(i32, i32), String> {
    let (x, y) = s.split_once(',').ok_or("expected X,Y")?;
    let n = |v: &str| v.trim().parse::<i32>().map_err(|e| format!("{v}: {e}"));
    Ok((n(x)?, n(y)?))
}

fn parse_tab(s: &str) -> Result<Tab, String> {
    match s {
        "live" => Ok(Tab::Live),
        "chain" => Ok(Tab::Chain),
        "settings" => Ok(Tab::Settings),
        _ => Err(format!("{s}: live, chain or settings")),
    }
}
