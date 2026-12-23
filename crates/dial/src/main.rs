//! dial switches Claude, Codex and Antigravity accounts across CLIs, desktop
//! apps and remote machines, and shows every account's live usage limits.

fn main() {
    let args: Vec<String> = std::env::args_os()
        .skip(1)
        .map(|a| a.to_string_lossy().into_owned())
        .collect();
    dial::cmd::main(args);
}
