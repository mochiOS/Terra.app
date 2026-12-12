//! Signed, non-windowed host for the startup-linked WebKit library.
#[cfg(target_os = "mochios")]
mod engine;
#[cfg(target_os = "mochios")]
fn main() -> Result<(), String> {
    engine::run_host()
}

#[cfg(not(target_os = "mochios"))]
fn main() {
    eprintln!("The Terra engine host requires mochiOS.");
    std::process::exit(1);
}
