//! `fabrial popup`: the window a click on the tray icon opens. The service
//! starts it; run by hand, it opens the same way.

#[derive(clap::Args)]
pub struct Args {
    /// Where the tray icon was clicked, as X,Y on the screen; 0,0 when the
    /// panel doesn't say.
    #[arg(long, value_parser = parse_point, value_name = "X,Y")]
    at: Option<(i32, i32)>,
    /// For tests: close after this many seconds.
    #[arg(long, hide = true, value_name = "SECONDS")]
    close_after: Option<f32>,
}

pub fn run(a: Args) -> anyhow::Result<()> {
    let _ = a.at;
    fabrial_popup::run(fabrial_popup::Options {
        close_after: a.close_after.map(std::time::Duration::from_secs_f32),
    })
}

fn parse_point(s: &str) -> Result<(i32, i32), String> {
    let (x, y) = s.split_once(',').ok_or("expected X,Y")?;
    let n = |v: &str| v.trim().parse::<i32>().map_err(|e| format!("{v}: {e}"));
    Ok((n(x)?, n(y)?))
}
