//! Shared by the native codec and Windows graphics build scripts.
pub fn ensure() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .parent()
        .unwrap();
    let script = root.join("tasks/vodka-deps.py");
    println!("cargo:rerun-if-changed={}", script.display());
    // The Python helper serializes concurrent Cargo jobs and verifies the cache.
    let status = std::process::Command::new(if cfg!(windows) { "python" } else { "python3" })
        .arg(script)
        .status()
        .expect("Python 3 is required to prepare the pinned Vodka build dependencies");
    assert!(status.success(), "Vodka dependency preparation failed");
}
