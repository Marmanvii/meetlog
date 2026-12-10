// Swift bridges in the ScreenCaptureKit crate link against the toolchain's
// compatibility libraries, so point the linker at whichever prefix is installed.

fn main() {
    if cfg!(target_os = "macos") {
        let Ok(out) = std::process::Command::new("xcode-select").arg("-p").output() else {
            return;
        };
        let prefix = String::from_utf8_lossy(&out.stdout).trim().to_string();
        for path in [
            format!("{prefix}/usr/lib/swift/macosx"),
            format!("{prefix}/Toolchains/XcodeDefault.xctoolchain/usr/lib/swift/macosx"),
        ] {
            if std::path::Path::new(&path).exists() {
                println!("cargo:rustc-link-search=native={path}");
            }
        }
    }
}
