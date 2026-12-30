fn main() {
    slint_build::compile("ui/app.slint").expect("failed to compile ui/app.slint");

    // Setting up the window overflows Windows' default 1 MiB main-thread stack in
    // debug builds. Linux already gives the main thread 8 MiB.
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        let arg = match std::env::var("CARGO_CFG_TARGET_ENV").as_deref() {
            Ok("msvc") => "/STACK:8388608",
            _ => "-Wl,--stack,8388608",
        };
        println!("cargo:rustc-link-arg-bins={arg}");
    }
}
