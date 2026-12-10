fn main() {
    println!("cargo:rerun-if-env-changed=CARGO_CFG_PANIC");
    assert_ne!(
        std::env::var("CARGO_CFG_PANIC").as_deref(),
        Ok("abort"),
        "native plugins require panic = \"unwind\""
    );
}
