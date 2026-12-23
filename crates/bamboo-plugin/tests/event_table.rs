//! 事件类型表由契约生成，和 C 头文件同一个办法：平时核对，设 `BAMBOO_GENERATE_EVENT_TABLE=1` 时重写。
//! 契约加了事件而 [`reach`] 没写它的回调借到什么，这里会红。
//!
//! The event table is generated from the contract the way the C header is: checked normally and
//! rewritten with `BAMBOO_GENERATE_EVENT_TABLE=1`. A new event whose reach is not stated in
//! [`reach`] fails here.
use bamboo_plugin::abi;
use std::{collections::BTreeMap, fmt::Write, path::Path};

include!("../../mc-bamboo-plugin-abi/src/contract.rs");

/// 回调里借到什么，照 `docs/plugin-api.md` 的「回调中的同步能力」。同一种事件有两条路径的写窄的那个。
/// What the callback borrows, per `docs/plugin-api.md`. Events with two paths state the narrower.
fn reach(kind: u16) -> Option<&'static str> {
    Some(match kind {
        0..=4 | 8..=11 | 16 | 22 | 23 | 50 | 136 | 207..=210 | 214 => "Full",
        5..=7 => "Placing",
        32..=37 | 47 | 212 => "Nowhere",
        48 | 49 | 213 => "Wire",
        12..=15 | 17..=21 | 24..=26 | 38..=41 | 105 | 106 | 115..=129 | 131..=135 => "Subject",
        137 | 138 | 140 | 152..=156 | 177 | 181..=191 | 211 | 216 => "Subject",
        27..=31 | 42..=46 | 100 | 103 | 109..=114 | 143..=148 | 157..=161 => "Mob",
        163..=176 | 178..=180 | 192..=204 | 206 => "Mob",
        51..=99 | 101 | 102 | 104 | 107 | 108 | 130 | 139 | 141 | 142 => "Blocks",
        149..=151 | 162 | 205 | 215 => "Blocks",
        _ => return None,
    })
}

struct Field {
    name: &'static str,
    ty: &'static str,
    doc: String,
}

#[test]
fn the_event_table_matches_the_contract() {
    let mut kinds = BTreeMap::new();
    let mut records = Vec::new();
    macro_rules! number {
        ($(#[$d:meta])* $name:ident: u16 = $value:expr) => {
            kinds.insert(stringify!($name), $value as u16)
        };
        ($($t:tt)*) => {};
    }
    macro_rules! status {
        ($($t:tt)*) => {};
    }
    macro_rules! alias {
        ($($t:tt)*) => {};
    }
    macro_rules! callback {
        ($($t:tt)*) => {};
    }
    macro_rules! record {
        ($(#[$d:meta])* $name:ident { $($(#[$f:meta])* $field:ident: $ty:ty),* $(,)? }) => {
            records.push((stringify!($name), vec![$(Field {
                name: stringify!($field),
                ty: stringify!($ty),
                doc: concat!($(stringify!($f)),*).to_owned(),
            }),*]))
        };
    }
    records!();

    let shouted = |name: &str| {
        let mut out = String::new();
        for c in name.chars() {
            if c.is_ascii_uppercase() && !out.is_empty() {
                out.push('_');
            }
            out.push(c.to_ascii_uppercase());
        }
        out
    };
    let events = records.into_iter().filter_map(|(name, fields)| {
        let first = fields.first()?;
        (first.name == "header" && first.ty == "EventHeader").then(|| {
            let constant = shouted(name);
            let kind = kinds[constant.as_str()];
            (kind, (name, constant, fields))
        })
    });
    let events: BTreeMap<_, _> = events.collect();
    assert_eq!(events.len(), abi::EVENT_COUNT);

    let mut out = String::from(
        "// 由契约生成，不手改：BAMBOO_GENERATE_EVENT_TABLE=1 cargo test -p bamboo-plugin --test event_table\n\
         // Generated from the contract with the command above; do not edit.\n\
         events! {\n",
    );
    for (kind, (name, constant, fields)) in &events {
        let reach = reach(*kind).unwrap_or_else(|| {
            panic!("{kind} {name}: say what its callback borrows in `reach`, tests/event_table.rs")
        });
        let of = |ty: &str| {
            let all = fields.iter().filter(|field| field.ty == ty);
            all.map(|field| field.name).collect::<Vec<_>>().join(" ")
        };
        let yes = |on: bool| if on { "yes" } else { "no" };
        let player = match fields.iter().find(|field| field.name == "player") {
            None => "never",
            // 契约里这几条写着可为零，但事件本身就是玩家做的事，宿主总是填上。
            // The contract allows zero here, but only a player causes these and the host says who.
            Some(_) if matches!(kind, 31 | 38..=41) => "always",
            Some(field) if field.doc.contains('零') => "maybe",
            Some(_) => "always",
        };
        let precise = match kind {
            0..128 => abi::PRECISE_ENTITY_EVENTS >> kind & 1 == 1,
            _ => abi::PRECISE_EXTENDED_EVENTS >> (kind - 128) & 1 == 1,
        };
        writeln!(
            out,
            "    {name} {constant} {reach} cancel={} player={player} precise={} dim={} str[{}] bytes[{}];",
            yes(abi::cancellable(*kind)),
            yes(precise),
            yes(fields.iter().any(|field| field.name == "dimension")),
            of("Str"),
            of("Bytes"),
        )
        .unwrap();
    }
    out.push_str("}\n");
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("src/kit/event_table.rs");
    if std::env::var_os("BAMBOO_GENERATE_EVENT_TABLE").is_some() {
        std::fs::write(&path, &out).unwrap();
    }
    let kept = std::fs::read_to_string(&path).unwrap();
    assert!(
        kept == out,
        "the contract changed; run BAMBOO_GENERATE_EVENT_TABLE=1 cargo test -p bamboo-plugin --test event_table"
    );
}
