//! 测试用：不用 SDK、只写了三个导出的组件，像别的语言会做的那样。
//! Test fixture: a component with just three exports and no SDK, as other languages would write one.
wit_bindgen::generate!({
    path: "../wit/1.4.0",
    inline: r#"
        package test:tiny;
        world tiny {
            include bamboo:plugin/base@1.4.0;
            use bamboo:plugin/types@1.4.0.{player-chat};
            export on-player-chat: func(event: player-chat, %flags: u16, user: u64) -> s32;
        }
    "#,
    world: "test:tiny/tiny",
    generate_all,
});

const PLAYER_CHAT: u16 = 2;
const BLOCK_BREAK: u16 = 4;
const TOO_OLD: i32 = 6;

struct Tiny;

impl Guest for Tiny {
    fn manifest() -> String {
        "id = \"tiny\"\nversion = \"1.0.0\"\nabi = \"1.4\"\n".into()
    }
    fn load(_: String) -> i32 {
        // 没导出的只是不能登记。 / What is not exported just cannot be registered.
        let missing = [
            listen(BLOCK_BREAK, 2, 0, 0),
            command("tiny", 0, 0),
            permission_provider(0),
            provide_call("tiny.echo", 1, 0),
            on_islands_merged(0, 0),
        ];
        if missing != [Err(TOO_OLD); 5] {
            return 5;
        }
        listen(PLAYER_CHAT, 2, 0, 0).err().unwrap_or(0)
    }
    fn on_player_chat(event: PlayerChat, flags: u16, _: u64) -> i32 {
        // 任务也叫不回来。 / Neither could a task be answered.
        let task = run_global(1, 0);
        let _ = message(
            event.player,
            &format!("tiny heard {} {task:?}", event.text),
            false,
        );
        i32::from(flags)
    }
}

export!(Tiny);
