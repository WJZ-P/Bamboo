use super::*;

const OLD: &str = "\
# 每次签到给多少
reward = 5

# 示例菜单，可以整段删掉
[menus.shop]
title = \"商店\"
";
const NEW: &str = "\
# 每次签到给多少
reward = 5
# 连着签的加成
streak_bonus = 2   # 0 = 关

# 示例菜单，可以整段删掉
[menus.shop]
title = \"商店\"
rows = 3

# 全服公告
[broadcast]
enabled = false
# 说什么
text = \"\"\"
{player}
签到了\"\"\"

# 新的例子
[menus.bank]
title = \"银行\"
[[menus.bank.buttons]]
slot = 1
";

fn add(mine: &str) -> (String, Vec<String>) {
    add_missing(mine, &names(OLD), NEW).unwrap()
}

#[test]
fn new_options_arrive_with_their_comments_and_nothing_else_changes() {
    let mine = "\
# 我的服，别动
reward = 50 # 过年翻十倍

[menus.shop]
title   =   \"小卖部\"
# 结尾备注";
    let (text, added) = add(mine);
    assert_eq!(
        added,
        [
            "streak_bonus",
            "menus.shop.rows",
            "broadcast.enabled",
            "broadcast.text"
        ]
    );
    assert_eq!(
        text,
        "\
# 我的服，别动
reward = 50 # 过年翻十倍
# 连着签的加成
streak_bonus = 2   # 0 = 关

[menus.shop]
title   =   \"小卖部\"
rows = 3
# 结尾备注

# 全服公告
[broadcast]
enabled = false
# 说什么
text = \"\"\"
{player}
签到了\"\"\"
"
    );
    // 每一行原文都还在，顺序没变。 / Every original line is still there in order.
    let mut rest = text.lines();
    assert!(mine.lines().all(|line| rest.any(|other| other == line)));
    // 再来一次什么都不补。 / A second time adds nothing.
    assert!(add(&text).1.is_empty());
}

#[test]
fn windows_line_endings_and_other_shapes_survive() {
    let (text, added) = add("reward = 1\r\n\r\n[menus.shop]\r\ntitle = 'x'\r\n");
    assert_eq!(added.len(), 4);
    assert_eq!(text.matches('\n').count(), text.matches("\r\n").count());
    // 写成一行的表、点分的键不去改写。 / Inline tables and dotted keys are not rewritten.
    let (text, added) = add("menus = { shop = { title = 'x' } }\nbroadcast.enabled = true\n");
    assert_eq!(added, ["streak_bonus"], "{text}");
    let (text, _) = add("");
    assert!(
        text.starts_with("# 连着签的加成\nstreak_bonus = 2"),
        "{text}"
    );
    assert!(add_missing("reward = ", &names(OLD), NEW).is_none());
}

#[test]
fn what_the_owner_deleted_stays_deleted() {
    let (text, added) = add("reward = 1\n");
    assert!(!text.contains("menus"), "{text}");
    assert_eq!(
        added,
        ["streak_bonus", "broadcast.enabled", "broadcast.text"]
    );
}

#[derive(Debug, serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Settings {
    reward: i64,
    #[serde(default)]
    streak_bonus: i64,
    #[serde(default)]
    menus: BTreeMap<String, Menu>,
    #[serde(default)]
    broadcast: Option<toml::Table>,
}
#[derive(Debug, serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Menu {
    #[allow(dead_code)]
    title: String,
    #[serde(default)]
    rows: u8,
    #[serde(default)]
    buttons: Vec<Button>,
}
#[derive(Debug, serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Button {
    slot: u8,
}
/// 上一版的结构体：新选项它一个都不认识。 / The struct of the version before.
#[derive(Debug, serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Before {
    reward: i64,
    menus: BTreeMap<String, MenuBefore>,
}
#[derive(Debug, serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct MenuBefore {
    title: String,
}

#[test]
fn upgrading_going_back_and_upgrading_again() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("shop/config.toml");
    let first = load::<Before>(&path, OLD).unwrap();
    assert_eq!((first.value.reward, first.notes().len()), (5, 0));
    assert_eq!(fs::read_to_string(&path).unwrap(), OLD);

    fs::write(&path, OLD.replace("reward = 5", "reward = 50")).unwrap();
    let next = load::<Settings>(&path, NEW).unwrap();
    assert_eq!((next.value.reward, next.value.streak_bonus), (50, 2));
    assert_eq!(next.value.menus["shop"].rows, 3);
    assert!(next.value.menus["shop"].buttons.is_empty() && next.value.broadcast.is_some());
    assert!(
        next.notes()[0].contains("streak_bonus, menus.shop.rows"),
        "{:?}",
        next.notes()
    );
    let upgraded = fs::read_to_string(&path).unwrap();

    // 装回旧版：照样读得了，文件一个字不动，只提醒。 / Going back reads it, changes nothing, only warns.
    let back = load::<Before>(&path, OLD).unwrap();
    assert_eq!((back.value.reward, back.added.len()), (50, 0));
    assert_eq!(back.value.menus["shop"].title, "商店");
    let keys: Vec<_> = back.unknown.iter().map(|u| u.key.as_str()).collect();
    assert!(
        ["streak_bonus", "rows", "broadcast"]
            .iter()
            .all(|key| keys.contains(key)),
        "{keys:?}"
    );
    assert_eq!(fs::read_to_string(&path).unwrap(), upgraded);

    // 服主删掉一项，再升上来不会又冒出来。 / One the owner removed does not come back.
    fs::write(&path, upgraded.replace("streak_bonus = 2   # 0 = 关\n", "")).unwrap();
    load::<Before>(&path, OLD).unwrap();
    let again = load::<Settings>(&path, NEW).unwrap();
    assert_eq!((again.value.streak_bonus, again.added.len()), (0, 0));
    // 目录里只有配置和记录，没有剩下的临时文件。 / No temporary file is left behind.
    assert_eq!(fs::read_dir(path.parent().unwrap()).unwrap().count(), 2);
}

#[test]
fn a_file_from_before_this_existed_is_only_recorded() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.toml");
    fs::write(&path, "reward = 9\n").unwrap();
    let loaded = load::<Settings>(&path, OLD).unwrap();
    assert!(loaded.notes().is_empty());
    assert_eq!(fs::read_to_string(&path).unwrap(), "reward = 9\n");
    let loaded = load::<Settings>(&path, NEW).unwrap();
    assert_eq!(
        loaded.added,
        ["streak_bonus", "broadcast.enabled", "broadcast.text"]
    );
}

#[test]
fn mistakes_name_the_line_and_leave_the_file_alone() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.toml");
    let why = |text: &str| {
        load::<Settings>(&path, OLD).ok();
        fs::write(&path, text).unwrap();
        let mistake = load::<Settings>(&path, NEW).unwrap_err().to_string();
        assert_eq!(fs::read_to_string(&path).unwrap(), text);
        mistake
    };
    assert!(why("reward = 5\nreward = \n").starts_with("config.toml:2: "));
    let wrong = why("# x\nreward = 'five'\nstreak_bonus = 1\nbroadcast = {}\n");
    assert!(wrong.starts_with("config.toml:2: invalid type"), "{wrong}");
    let missing = why("rewrad = 5\nstreak_bonus = 1\nbroadcast = {}\n");
    assert_eq!(
        missing,
        "config.toml: missing field `reward`; line 1 has an unknown option `rewrad`"
    );
}

#[test]
fn unknown_options_are_named_wherever_they_are() {
    let text = "\
reward = 1
streak_bonos = 3
[menus.shop]
title = 'x'
[[menus.shop.buttons]]
slot = 1
[[menus.shop.buttons]]
slot = 2
colour = 'red'
";
    let (value, unknown) = parse::<Settings>(text).unwrap();
    assert_eq!(value.menus["shop"].buttons[1].slot, 2);
    let mut unknown = unknown;
    unknown.sort_by_key(|unknown| unknown.line);
    assert_eq!(
        unknown,
        [
            Unknown {
                line: 2,
                key: "streak_bonos".into(),
                meant: Some("streak_bonus".into())
            },
            Unknown {
                line: 9,
                key: "colour".into(),
                meant: None
            },
        ]
    );
}

#[cfg(unix)]
#[test]
fn permissions_links_and_read_only_folders_are_respected() {
    use std::os::unix::fs::{PermissionsExt as _, symlink};
    let dir = tempfile::tempdir().unwrap();
    let real = dir.path().join("real/config.toml");
    load::<Settings>(&real, OLD).unwrap();
    fs::set_permissions(&real, fs::Permissions::from_mode(0o640)).unwrap();
    let link = dir.path().join("config.toml");
    symlink(&real, &link).unwrap();
    assert_eq!(load::<Settings>(&link, NEW).unwrap().added.len(), 4);
    assert!(fs::symlink_metadata(&link).unwrap().is_symlink());
    assert_eq!(
        fs::metadata(&real).unwrap().permissions().mode() & 0o777,
        0o640
    );

    // 写不进去也照样能开服。 / A folder that cannot be written still lets the server start.
    fs::write(&real, OLD).unwrap();
    fs::write(offered_path(&real), record(&names(OLD))).unwrap();
    let folder = real.parent().unwrap();
    fs::set_permissions(folder, fs::Permissions::from_mode(0o555)).unwrap();
    let writable = fs::File::create(folder.join("probe")).is_ok(); // root
    let loaded = load::<Settings>(&real, NEW).unwrap();
    fs::set_permissions(folder, fs::Permissions::from_mode(0o755)).unwrap();
    if !writable {
        assert!(loaded.unwritten.is_some() && loaded.notes().len() == 1);
        assert_eq!(fs::read_to_string(&real).unwrap(), OLD);
    }
}
