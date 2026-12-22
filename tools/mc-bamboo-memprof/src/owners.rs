//! 把一段调用栈归到一个「归属」上的规则。
//!
//! 规则按顺序看，第一条有任意一个模式出现在任意一层函数名里的规则胜出，所以具体的
//! 规则放前面，兜底的放后面。
//!
//! Rules that map a call stack to an owner. Rules are tried in order and the
//! first one with any pattern found in any frame wins, so specific rules come
//! first and catch-alls last.

/// `(归属, 模式列表)`。
///
/// `(owner, patterns)`.
const RULES: &[(&str, &[&str])] = &[
    // 完工组装走的函数也在 `worldgen` / `worldgen_features` 模块里，要排在生成规则之前。
    // Final assembly runs through functions of the worldgen modules too, so
    // these come before the generation rules.
    (
        "chunk packets: bodies pre-encoded for sending",
        &["preencode_body"],
    ),
    (
        "loaded chunks: blocks, biomes, heightmaps, columns",
        &["build_region_column", "chunk_assemble::assemble"],
    ),
    (
        "worldgen: structure templates (parsed NBT)",
        &["structure::template::"],
    ),
    (
        "worldgen data: shared Worldgen (raw JSON, noise settings, density, biomes)",
        &["Worldgen::parse", "Worldgen::load", "Worldgen::shared"],
    ),
    (
        "worldgen per thread: feature registry copy (cloned JSON)",
        &["feature::registry::Registry::parse"],
    ),
    (
        "worldgen per thread: biome climate search tree copy",
        &["climate::bucketize", "climate::build"],
    ),
    (
        "worldgen per thread: template pools and structure state",
        &[
            "TemplatePools::parse",
            "WorldStructureState",
            "worldgen_structures::with_thread",
        ],
    ),
    (
        "worldgen per thread: generators (seeded noises, compiled samplers)",
        &[
            "Generator::with_settings",
            "sampler::Compiler",
            "NoiseStackBuilder",
            "SeededRouter",
        ],
    ),
    (
        "worldgen cache: terrain (hot and cold tiers)",
        &[
            "worldgen_compact::",
            "worldgen::cached_terrain",
            "Generator::terrain_inner",
            "worldgen_cache::",
        ],
    ),
    (
        "worldgen cache: light sections of terrain",
        &["light_base::"],
    ),
    (
        "worldgen cache: feature writes",
        &[
            "worldgen_features::center_writes",
            "feature::world::last_writes",
            "FeatureWorld::new",
            "run_features_filtered",
            "worldgen_features::",
        ],
    ),
    (
        "loaded chunks: light",
        // 生成时算出的光照数组直接交给已加载的区块，不再复制。
        // Light arrays computed by generation go to the loaded chunk uncopied.
        &["light::generate::light_of"],
    ),
    (
        "worldgen: other (in-flight generation, small tables)",
        &["mc_bamboo_worldgen::", "mc_bamboo_game::worldgen"],
    ),
    (
        "chunk packets: encoded and compressed frames",
        &[
            "chunk_encoding::",
            "SharedFrames",
            "chunk_tracking::send_chunks",
        ],
    ),
    (
        "save path: chunks packed for disk, region files",
        &["packed_for_disk", "mc_bamboo_storage::", "save_session::"],
    ),
    ("loaded chunks: light", &["mc_bamboo_world::light::"]),
    (
        "loaded chunks: blocks, biomes, heightmaps, columns",
        &[
            "mc_bamboo_world::chunk::",
            "mc_bamboo_world::column::",
            "mc_bamboo_world::palette::",
            "mc_bamboo_world::store::",
            "RegionColumn",
            "DirectorHost",
        ],
    ),
    (
        "chunk director and tickets",
        &["mc_bamboo_world::director::", "mc_bamboo_world::ticket::"],
    ),
    (
        "item component defaults",
        &["mc_bamboo_protocol::components::"],
    ),
    (
        "players: advancement and recipe progress",
        &["mc_bamboo_advancements::", "mc_bamboo_game::advancements::"],
    ),
    ("command graph", &["mc_bamboo_command::"]),
    ("loot tables", &["mc_bamboo_loot::"]),
    ("recipes", &["mc_bamboo_recipes::"]),
    ("tick profiler", &["mc_bamboo_game::profiler::"]),
    (
        "sin/cos lookup tables",
        &["sin_table", "mth::cos", "mth::sin", "mth_sin"],
    ),
    (
        "world thread: regions, players, entities, everything else in game",
        &["mc_bamboo_game::", "mc_bamboo_blocks::"],
    ),
    (
        "network: connections, tokio runtime, TLS",
        &["mc_bamboo_server::", "tokio::", "mc_bamboo_auth::"],
    ),
    (
        "logging and profiler bookkeeping",
        &["tracing", "bamboo_memprof::"],
    ),
];

pub fn owner_of(names: &[String]) -> &'static str {
    // v0 修饰名把方法写成 `<模块::类型>::方法`，规则里不带尖括号。
    // v0 names spell a method `<module::Type>::method`; the rules leave the
    // brackets out.
    let names: Vec<String> = names
        .iter()
        .map(|name| name.replace(['<', '>'], ""))
        .collect();
    for (owner, patterns) in RULES {
        let hit = patterns
            .iter()
            .any(|pattern| names.iter().any(|name| name.contains(pattern)));
        if hit {
            return owner;
        }
    }
    "other (no rule matched)"
}
