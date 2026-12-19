//! Installed as an integration test in the extracted, renamed starter project only.
use bamboo_plugin_test::{Output, World};
use std::path::Path;

#[test]
fn load_the_packaged_plugin_and_run_its_command() {
    let directory = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/plugins");
    assert!(directory.join("my_greeter.zip").is_file());
    let mut builder = World::builder();
    // SAFETY: check-plugin-sdk.py uses a private workspace containing only its newly built ZIP.
    unsafe { builder.plugin_directory(directory) };
    let mut world = builder.build().unwrap();
    let plugins = world.plugins();
    assert_eq!(plugins.len(), 1, "{plugins:?}");
    assert_eq!(plugins[0].id, "my_greeter");
    assert_eq!(plugins[0].commands, ["hello"]);
    let player = world.join("Author").unwrap();
    world.take_output(player);
    assert!(world.command(player, "/my_greeter:hello Bamboo"));
    world.tick(2);
    let output = world.take_output(player);
    assert!(output.iter().any(|message| matches!(
        message,
        Output::SystemMessage { text, overlay: false } if text.literal() == Some("Hello, Bamboo!")
    )));
}
