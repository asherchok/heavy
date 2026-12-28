fn main() {
    println!("cargo:rerun-if-changed=../Cargo.toml");
    let text = std::fs::read_to_string("../Cargo.toml").expect("the command's Cargo.toml is next to app-linux");
    let version = text.lines().find_map(|l| l.strip_prefix("version = \"")?.strip_suffix('"')).expect("it has a version");
    println!("cargo:rustc-env=HEAVY_VERSION={version}");
}
