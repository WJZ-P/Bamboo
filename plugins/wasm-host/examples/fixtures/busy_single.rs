//! 测试用：取实例测量的单实例版。 / Test fixture: the single-instance variant of the borrowing measurement.
const MANIFEST: Manifest = Manifest::new("busy_single", "1.0.0").single();

include!("busy_body.rs");
