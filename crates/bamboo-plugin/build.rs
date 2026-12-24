fn main() {
    println!("cargo:rerun-if-env-changed=CARGO_CFG_PANIC");
    assert_ne!(
        std::env::var("CARGO_CFG_PANIC").as_deref(),
        Ok("abort"),
        "native plugins require panic = \"unwind\""
    );
    // 单独分发的源码里没有这份文档，那时就不测它的例子。
    // Source packages ship without this guide, and then its examples go untested.
    println!("cargo:rustc-check-cfg=cfg(has_guide)");
    println!("cargo:rerun-if-changed=../../docs/plugin-kit.md");
    if std::path::Path::new("../../docs/plugin-kit.md").exists() {
        println!("cargo:rustc-cfg=has_guide");
    }
}
