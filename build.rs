use std::{env, path::PathBuf, process::Command};

// The icon is optional for local builds without a resource compiler.
fn main() {
    println!("cargo:rerun-if-changed=assets/sideview.ico");
    println!("cargo:rerun-if-changed=assets/sideview.rc");
    let dir = PathBuf::from(env::var_os("OUT_DIR").unwrap());
    let msvc = env::var("CARGO_CFG_TARGET_ENV").unwrap() == "msvc";
    let file = dir.join(if msvc { "icon.res" } else { "icon.o" });
    let result = if msvc {
        Command::new("rc.exe")
            .args(["/nologo", "/fo"])
            .arg(&file)
            .arg("assets/sideview.rc")
            .status()
    } else {
        Command::new("windres")
            .args(["-i", "assets/sideview.rc", "-O", "coff", "-o"])
            .arg(&file)
            .status()
    };
    match result {
        Ok(status) if status.success() => println!("cargo:rustc-link-arg={}", file.display()),
        _ => println!(
            "cargo:warning=Could not compile the app icon. Building with the default icon."
        ),
    }
}
