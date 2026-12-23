#[cfg(target_os = "macos")]
fn main() {
    dial_app::mac::run();
}

#[cfg(not(target_os = "macos"))]
fn main() {
    eprintln!("The Dial app only runs on macOS. The dial command works everywhere.");
    std::process::exit(1);
}
