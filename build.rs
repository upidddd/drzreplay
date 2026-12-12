// Cargo.toml can't hold four numbers, so the version comes from VERSION
fn main() {
    let v = std::fs::read_to_string("VERSION").expect("VERSION file");
    println!("cargo:rustc-env=APP_VERSION={}", v.trim());
    println!("cargo:rerun-if-changed=VERSION");
    println!("cargo:rerun-if-changed=build.rs");
}
