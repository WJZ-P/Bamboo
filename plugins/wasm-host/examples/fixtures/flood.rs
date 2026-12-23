//! 测试用：不经标准库，直接往标准输出里一次塞几十兆。
//! Test fixture: bypasses std and pushes tens of megabytes at standard output in one write.
wit_bindgen::generate!({
    path: "../wit/1.4.0",
    inline: r#"
        package test:flood;
        world flood {
            include bamboo:plugin/base@1.4.0;
            import wasi:cli/stdout@0.2.0;
            export on-command: func(sender: u64, arguments: string, user: u64) -> s32;
        }
        package wasi:io@0.2.0 {
            interface error { resource error; }
            interface streams {
                use error.{error};
                variant stream-error { last-operation-failed(error), closed }
                resource output-stream {
                    write: func(contents: list<u8>) -> result<_, stream-error>;
                }
            }
        }
        package wasi:cli@0.2.0 {
            interface stdout {
                use wasi:io/streams@0.2.0.{output-stream};
                get-stdout: func() -> output-stream;
            }
        }
    "#,
    world: "test:flood/flood",
    generate_all,
});

struct Flood;

impl Guest for Flood {
    fn manifest() -> String {
        "id = \"flood\"\nversion = \"1.0.0\"\nabi = \"1.4\"\n".into()
    }
    fn load(_: String) -> i32 {
        command("flood", 0, 0).err().unwrap_or(0)
    }
    fn on_command(player: u64, arguments: String, _: u64) -> i32 {
        let bytes = arguments.parse().unwrap_or(0);
        let written = wasi::cli::stdout::get_stdout().write(&vec![b'x'; bytes]);
        let _ = message(player, &format!("wrote {}", written.is_ok()), false);
        0
    }
}

export!(Flood);
