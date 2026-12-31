#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
#[cfg(target_os = "linux")]
mod att;
#[cfg(any(test, feature = "demo"))]
mod demo;
mod dump;
mod joycon;
mod radio;
mod store;
#[cfg(test)]
mod tests;
mod ui;
mod usb;
mod worker;

fn main() -> eframe::Result {
    #[cfg(target_os = "linux")]
    {
        let a: Vec<String> = std::env::args().skip(1).collect();
        if let [flag, address] = &a[..]
            && flag == att::SPEED_ARG
        {
            let r = att::faster_link(address);
            if let Err(e) = &r {
                eprintln!("{e}");
            }
            std::process::exit(r.is_err() as i32);
        }
    }
    let (radio, root) = (radio::Radio::real(), store::default_root());
    #[cfg(feature = "demo")]
    let (radio, root) = if std::env::args().any(|a| a == "--demo") {
        let pads = demo::Pads::new(std::time::Duration::from_millis(20), demo::How::Works, usize::MAX);
        let root = std::env::temp_dir().join(format!("ounce-demo-{}", std::process::id()));
        (radio::Radio::Demo(pads), root)
    } else {
        (radio, root)
    };
    // A dump can be given as an argument.
    let file = std::env::args_os().skip(1).find(|a| a != "--demo").map(std::path::PathBuf::from);
    let options = eframe::NativeOptions {
        viewport: eframe::egui::ViewportBuilder::default()
            .with_title("Ounce Controller Kit")
            .with_app_id("ounce-controller-kit")
            .with_icon(ui::icon())
            .with_inner_size([760.0, 750.0])
            .with_min_inner_size([760.0, 480.0]),
        ..Default::default()
    };
    eframe::run_native(
        "ounce-controller-kit",
        options,
        Box::new(|cc| Ok(Box::new(ui::App::new(cc, radio, store::Store::new(root), file)))),
    )
}
