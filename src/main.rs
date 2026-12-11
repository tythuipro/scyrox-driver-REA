mod device;
mod gui;
mod protocol;
mod worker;

fn main() {
    let args: Vec<String> = std::env::args().collect();
    match args.get(1).map(|s| s.as_str()) {
        Some("--list") => {
            let cands = device::list_candidates();
            if cands.is_empty() {
                println!("no devices with VID 0x3554 / known PIDs");
            }
            for c in cands {
                println!("{c}");
            }
        }
        Some("--probe") => {
            let log = |s: &str| eprintln!("[hid] {s}");
            match device::open_device(None, None, 400, Box::new(move |s| log(s))) {
                Ok((label, mut dev)) => {
                    println!("device: {label}");
                    match dev.read_all(label.clone(), std::env::var("SCR_LIGHT").is_err()) {
                        Ok(s) => {
                            println!("report-rate: code={} hz={:?}", s.rate_code, s.rate_hz);
                            println!("current-dpi-grade: {}", s.grade);
                            for e in &s.dpi_values {
                                println!(
                                    "dpi grade {}: dpi={:?} dpi_y={:?} regs=({},{}) color={:?} u16=({},{},{})",
                                    e.grade, e.dpi, e.dpi_y, e.reg_x, e.reg_y, e.color, e.a, e.b, e.flag
                                );
                            }
                            println!("key-response-time/debounce: {}", s.debounce);
                            println!(
                                "battery: percent={:?} mv={:?} charging={}",
                                s.battery.percent(), s.battery.mv, s.charging
                            );
                            println!("version(raw): {} ascii={}", s.version_raw, s.version_ascii);
                            println!("angle={} lod_code={} sleep={}s sensor_mode={}", s.angle, s.lod_code, s.sleep_seconds, s.sensor_mode);
                            println!("keys: {:?}", s.keys.iter().take(6).map(|k| k.triple()).collect::<Vec<_>>());
                        }
                        Err(e) => {
                            eprintln!("error: {e}");
                            std::process::exit(1);
                        }
                    }
                }
                Err(e) => {
                    eprintln!("error: {e}");
                    std::process::exit(1);
                }
            }
        }
        _ => gui::run(),
    }
}
