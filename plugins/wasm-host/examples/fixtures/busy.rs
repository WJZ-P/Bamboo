//! 测试用：取实例测量的实例池版。 / Test fixture: the pooled variant of the borrowing measurement.
const MANIFEST: Manifest = Manifest::new("busy", "1.0.0").pooled();

include!("busy_body.rs");
