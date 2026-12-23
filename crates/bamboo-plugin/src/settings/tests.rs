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
    add_missing(mine, &names(OLD), NEW).unwrap().unwrap()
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

/// 服主手里只有 `[menus.shop]` 时，`menus` 自己的新选项不能掉进 `[menus.shop]`。
/// With only `[menus.shop]` in the file, a new option of `menus` itself must not end up in there.
#[test]
fn options_land_in_their_own_table_or_not_at_all() {
    let next =
        "[menus]\nrows = 3\n[menus.shop]\ntitle = 'x'\nsize = 1\n[menus.bank]\ntitle = 'b'\n";
    let old = names("[menus.shop]\ntitle = 'x'\n");
    let add = |mine: &str| add_missing(mine, &old, next).unwrap();
    let (text, added) = add("[menus.shop]\ntitle = 'mine'\n").unwrap();
    assert_eq!(added, ["menus.rows", "menus.shop.size", "menus.bank.title"]);
    assert_eq!(
        text,
        "[menus.shop]\ntitle = 'mine'\nsize = 1\n\n[menus]\nrows = 3\n\n[menus.bank]\ntitle = 'b'\n"
    );
    // 点分的键有几行就补几行，多行的值也完整。 / Dotted keys bring all their lines and whole values.
    let (text, added) = add_missing(
        "a = 1\n",
        &names("a = 1\n"),
        "a = 1\nd.e = [\n 1 ]\nd.f = 2\n",
    )
    .unwrap()
    .unwrap();
    assert_eq!(
        (&*text, added),
        ("a = 1\nd.e = [\n 1 ]\nd.f = 2\n", vec!["d".to_owned()])
    );
    // 上层写成了一行就整组不动，也不连累别的。 / An inline level above is left alone, and only that.
    let mine = "menus = { shop = { title = 'mine' } }\n";
    let (text, added) = add_missing(mine, &old, &format!("tax = 1\n{next}"))
        .unwrap()
        .unwrap();
    assert_eq!(
        (&*text, added),
        (&*format!("{mine}tax = 1\n"), vec!["tax".to_owned()])
    );
    // 记事本加的文件头还在最前面。 / A byte order mark stays in front.
    let (text, _) = add("\u{feff}[menus.shop]\r\ntitle = 'mine'\r\n").unwrap();
    assert!(text.starts_with("\u{feff}[menus.shop]\r\n") && text.contains("size = 1\r\n"));
    assert!(parse::<toml::Table>(&text).is_ok());
}

/// 找不到稳妥的位置时说一次要手工加什么。 / Without a safe place it says once what to add by hand.
#[test]
fn what_cannot_be_placed_is_named_once() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.toml");
    load::<toml::Table>(&path, "[a]\nx = 1\n").unwrap();
    // `d` 的两行中间夹着 `y`，搬不出完整的一段。 / The two lines of `d` have `y` between them.
    let next = "[a]\nx = 1\nd.e = 1\ny = 2\nd.f = 3\n";
    let loaded = load::<toml::Table>(&path, next).unwrap();
    let why = loaded.unwritten.expect("not placed");
    assert!(why.contains("please add a.d, a.y by hand"), "{why}");
    assert_eq!(fs::read_to_string(&path).unwrap(), "[a]\nx = 1\n");
    assert!(load::<toml::Table>(&path, next).unwrap().notes().is_empty());
}

#[test]
fn an_emptied_record_and_a_read_only_file_change_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.toml");
    load::<Settings>(&path, OLD).unwrap();
    fs::write(&path, "reward = 9\n").unwrap();
    // 记录清空后分不清哪些是服主删掉的。 / With the record emptied, deleted options cannot be told.
    fs::write(offered_path(&path), "").unwrap();
    assert!(load::<Settings>(&path, OLD).unwrap().added.is_empty());
    assert_eq!(fs::read_to_string(&path).unwrap(), "reward = 9\n");

    let writable = fs::metadata(&path).unwrap().permissions();
    let mut locked = writable.clone();
    locked.set_readonly(true);
    fs::set_permissions(&path, locked).unwrap();
    let loaded = load::<Settings>(&path, NEW).unwrap();
    assert!(loaded.unwritten.is_some() && loaded.added.is_empty());
    assert_eq!(fs::read_to_string(&path).unwrap(), "reward = 9\n");
    // 放开以后照样补上。 / Once it may be written they are added after all.
    fs::set_permissions(&path, writable).unwrap();
    assert_eq!(load::<Settings>(&path, NEW).unwrap().added.len(), 3);
}
