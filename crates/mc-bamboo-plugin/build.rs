fn main() {
    let target = std::env::var("TARGET").expect("缺少编译目标 / missing compilation target");
    println!("cargo:rustc-env=BAMBOO_PLUGIN_TARGET={target}");
}
