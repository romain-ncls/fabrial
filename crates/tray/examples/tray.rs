//! Shows the icon in the tray, cycling through its looks, and prints what
//! the panel sends on a click (where to put the popup):
//! `cargo run -p fabrial-tray --example tray -- [seconds] [popup command]`.
//! A left click runs the popup command, if given.

use std::process::Command;
use std::time::{Duration, Instant};

use anyhow::Result;
use fabrial_tray::icon::{self, Look, all_looks};
use ksni::blocking::TrayMethods;

struct Demo {
    look: Look,
    popup: Option<String>,
}

impl ksni::Tray for Demo {
    fn id(&self) -> String {
        "fabrial-demo".into()
    }
    fn title(&self) -> String {
        "fabrial (demo)".into()
    }
    fn category(&self) -> ksni::Category {
        ksni::Category::Hardware
    }
    fn icon_pixmap(&self) -> Vec<ksni::Icon> {
        [22, 32, 48]
            .into_iter()
            .filter_map(|size| {
                Some(ksni::Icon {
                    width: size as i32,
                    height: size as i32,
                    data: icon::argb32(&self.look, size).ok()?,
                })
            })
            .collect()
    }
    fn activate(&mut self, x: i32, y: i32) {
        println!("left click: x {x}, y {y}");
        if let Some(cmd) = &self.popup {
            let _ = Command::new("sh").args(["-c", cmd]).spawn();
        }
    }
    fn secondary_activate(&mut self, x: i32, y: i32) {
        println!("middle click: x {x}, y {y}");
    }
    fn menu(&self) -> Vec<ksni::MenuItem<Self>> {
        use ksni::menu::StandardItem;
        vec![
            StandardItem {
                label: "Open fabrial".into(),
                activate: Box::new(|_| println!("menu: open")),
                ..Default::default()
            }
            .into(),
        ]
    }
}

fn main() -> Result<()> {
    let mut args = std::env::args().skip(1);
    let seconds: f32 = args.next().map(|s| s.parse()).transpose()?.unwrap_or(30.);
    let popup = args.next();
    let looks = all_looks();
    let handle = Demo {
        look: looks[0],
        popup,
    }
    .spawn()?;
    let start = Instant::now();
    let mut i = 0;
    while start.elapsed().as_secs_f32() < seconds {
        std::thread::sleep(Duration::from_millis(400));
        i = (i + 1) % looks.len();
        let look = looks[i];
        handle.update(|d| d.look = look);
    }
    handle.shutdown().wait();
    Ok(())
}
