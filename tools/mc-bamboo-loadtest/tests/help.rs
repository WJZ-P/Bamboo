use std::process::Command;

#[test]
fn help_exits_before_dispatch_or_option_validation() {
    for mode in [None, Some("serve"), Some("describe"), Some("tick-bench")] {
        for flag in ["--help", "-h"] {
            let output = Command::new(env!("CARGO_BIN_EXE_bamboo-loadtest"))
                .args(mode)
                .args([flag, "--scenario", "invalid"])
                .output()
                .unwrap();
            assert!(output.status.success(), "{mode:?} {flag}");
            assert!(output.stderr.is_empty());
            let text = String::from_utf8(output.stdout).unwrap();
            assert!(text.starts_with("Usage:"));
            for option in ["--bots", "--max-players", "--dim-bots", "--ticks"] {
                assert!(text.contains(option));
            }
        }
    }
}
