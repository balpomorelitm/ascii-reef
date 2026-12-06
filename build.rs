// Links the icon, version information, the screen saver name (string 1)
// and the manifest into AsciiReef.exe (shipped as AsciiReef.scr).

fn main() {
    println!("cargo:rerun-if-changed=res/AsciiReef.rc");
    println!("cargo:rerun-if-changed=res/AsciiReef.ico");
    println!("cargo:rerun-if-changed=res/AsciiReef.manifest");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    let version = std::env::var("CARGO_PKG_VERSION").unwrap();
    let mut parts: Vec<u32> = version.split(['.', '-', '+']).take(3).map(|p| p.parse().unwrap_or(0)).collect();
    parts.resize(4, 0);
    let num = format!("VERSION_NUM={},{},{},{}", parts[0], parts[1], parts[2], parts[3]);
    let text = if cfg!(all(windows, target_env = "gnu")) {
        // embed-resource selects windres on a Windows GNU build host.
        // windres passes the definition through another command line.
        format!("VERSION_STR=\\\"{version}\\\"")
    } else {
        format!("VERSION_STR=\"{version}\"")
    };
    embed_resource::compile_for("res/AsciiReef.rc", ["AsciiReef"], [num, text]).manifest_required().unwrap();
}
