// Plain text for assistants that do not run the reference page's JavaScript.
// Use the same checked ABI, WIT and SDK declarations as the interactive cards.
import { folder, version } from "./wit.mjs";

const base = "https://wjz-p.github.io/Bamboo/";
const raw = "https://raw.githubusercontent.com/WJZ-P/Bamboo/main/";

function methodText({ name, description, notes, native, call, args, wasm, wasmCall, wit }) {
  return [
    `## ${name} — ${description} [${wasm ? "Native + WASM" : "Native only"}]`,
    notes,
    "Native Rust: " + native,
    "Native example: " + call,
    "C ABI: BambooStatus (*" + name + ")(" + args + ");",
    ...(wasm ? ["WASM Rust: " + wasm, "WASM example: " + wasmCall, "WIT: " + wit] : []),
  ].join("\n");
}

function eventText({ id, name, key, label, doc, cancel, fields, callback, record }) {
  return [
    `## #${id} ${name} / ${key} — ${label} [${callback ? "Native + WASM" : "Native only"}; cancellable=${cancel}]`,
    doc.trim().replace(/^\s*\/\/\/\s*/gm, ""),
    `Native Rust: registrar.event(abi::${key}, abi::NORMAL, false, 0)?;`,
    ...(callback ? [`WASM Rust: registrar.event(kind::${key}, priority::NORMAL, false, 0)?;`, "WIT export: " + callback, "WIT payload: " + record] : []),
    ...fields.map(([, note, field, type]) => `- ${field}: ${type} — ${note}`),
  ].join("\n");
}

export function pluginFiles(api, catalog, template, guest) {
  const { abi, methods, suggestion, reply, data } = api;
  const { events } = catalog;
  if (abi !== catalog.abi || !guest) throw Error("Check plugin ABI and WASM guide example");
  const shared = methods.filter(m => m.wasm).length;
  const supported = events.filter(e => e.callback).length;
  const index = `# Bamboo — Minecraft Java 服务端插件开发 / Plugin development

> C ABI ${abi} · WASM WIT ${version}。与本次 Pages 构建使用同一套源码。已有项目以目标服务器及其配套 SDK 为准。

## 开始前

- 先确认目标版本、插件类型和需求。Bamboo 使用自己的 SDK，不使用 Bukkit/Paper 的 Java API。
- 原生插件支持全部 ${methods.length} 个宿主接口和 ${events.length} 个事件。Rust 从 bamboo_plugin::prelude 开始：在 load 里登记 fn(&self, e: On<事件名>)，用 plugin! 导出，其余接口用 server.api() 调。照编号登记的底层写法（registrar.event、on_event、export_plugin!）也可用，两种不混在一个插件里。
- WASM 组件支持其中 ${shared} 个接口和 ${supported} 个事件，标着 Native only 的不能用。Rust 使用 bamboo_wasm，在 load 注册，通过 api:: 调用。add-suggestion 和 network-reply 是回调辅助导入。清单必须写 .pooled() 或 .single()；实例池里各实例内存不互通，全服共用的数据用 Shared、Counter 或 kv（WIT 的 kv-*），不要用 static 或 Mutex。
- 组件文件名为 <id>.wasm，服务器中的身份为 wasm.<id>。各组件独立持有权限声明、消息通道、菜单、目标和账本。用较早的已发布 SDK 编的组件照样能装。
- 先查回调允许的操作。不要跨回调保存借用对象；延迟操作优先保存 UUID，调度到目标上下文，处理离线和区块卸载。只取消 cancellable=true 的事件。
- 交付时说明依赖、文件位置、构建和测试步骤，区分实际运行的结果与尚未验证的步骤。

## 按任务读取 / Read only what you need

- [原生模板与 WASM 示例](${base}ai/examples.txt)：从零创建、编译、安装。
- [宿主接口](${base}ai/api.txt)：按函数名查用途、参数、Rust 签名、C ABI、WIT 和限制。
- [事件](${base}ai/events.txt)：按名称或编号查注册、字段、取消规则和 WASM 支持。
- [完整参考](${base}llms-full.txt)：以上内容合并为一份纯文本，适合离线阅读。

## 深入查阅 / Source references

- [插件指南](${raw}docs/plugin-guide.md)
- [高层写法：事件、任务、流程、命令、菜单、存储](${raw}docs/plugin-kit.md)
- [只读箱子、原版对话框与按钮配置](${raw}plugins/bamboo-menus/README.md)
- [普通僵尸改换目标和独立插件否决](${raw}crates/bamboo-plugin-test/tests/mob_hooks/targets.rs)
- [生物 AI、装备与选敌示例](${raw}crates/bamboo-plugin-test/tests/mob_hooks.rs)
- [生物导航、优先级与返航](${raw}crates/bamboo-plugin-test/tests/navigation.rs)
- [世界控制、可见性、商店和银行示例](${raw}crates/bamboo-plugin-test/tests/services.rs)
- [双插件属性、装备和受伤结算](${raw}crates/bamboo-plugin-test/tests/combat.rs)
- [数值范围与调用条件](${raw}docs/plugin-api-1.3.md)
- [WASM 导航与战斗](${raw}plugins/wasm-host/examples/fixtures/parity.rs)
- [WASM 窗口、物品、方块、区域、同步服务与共用数据](${raw}plugins/wasm-host/examples/fixtures/modern.rs)
- [WASM 网络与权限](${raw}plugins/wasm-host/examples/fixtures/gateway.rs)
- [WASM 离线存档、方块变化和后台读区块](${raw}plugins/wasm-host/examples/fixtures/archive.rs)
- [WASM 登录结论、隐身、改聊天、运行命令和权限提供者](${raw}plugins/wasm-host/examples/fixtures/warden.rs)
- [回调权限、调度和生命周期](${raw}docs/plugin-api.md)
- [C 头文件](${raw}crates/mc-bamboo-plugin-abi/include/bamboo_plugin.h)
- [WIT](${raw}${folder}plugin.wit)`;

  const examples = `# Bamboo ${abi} — 插件示例 / Examples

## Native Rust

在仓库或配套 SDK 根目录执行（示例 ID: my_greeter；包名: my-greeter）：

    cargo fetch --locked
    python3 tools/new-plugin.py my_greeter --name "My Greeter"
    cargo test --offline -p my-greeter
    python3 tools/my-greeter/package.py --output-dir target/plugin-packages

编辑 tools/my-greeter/src/lib.rs，保留脚手架生成的 Cargo.toml 和 plugin.toml。把 my_greeter.zip 整包放进服务端 plugins/，启动后用 plugins 命令检查加载结果。
以下是 tools/plugin-template/src/lib.rs，含进程内测试：

\`\`\`rust
${template.trim()}
\`\`\`

## Native Rust — 菜单与单个生物（底层写法）

只读箱子：在 on_load 注册 registrar.event(abi::INVENTORY_CLICK, abi::HIGHEST, true, 0)?。
在玩家命令中创建独立物品副本，不能把 ItemCopy 留到下次回调：

    let mut slots = vec![None; 27];
    slots[13] = Some(api.new_item(api.registry_id(abi::REGISTRY_ITEM, "minecraft:book")?, 1)?);
    api.open_chest(player, "指南", &slots, 42)?;

在 on_event 中只处理本插件窗口，并在执行时再次检查所需权限。其他窗口的 NOT_FOUND 应直接跳过：

    if let EventData::InventoryClick(c) = event.data
        && api.chest_user(event.player, c.container) == Ok(42)
        && c.slot == 13 && c.button == 0 {
        api.finish_chest(event.player, c.container, "/help")?;
    }

给本岛玩家打开原版按钮对话框（serde_json）。不要借用真实箱子或修改玩家背包来模拟按钮：

    let dialog = serde_json::json!({
        "type": "minecraft:multi_action", "title": "菜单", "pause": false,
        "actions": [{"label":"帮助","action":{"type":"minecraft:run_command","command":"/help"}}]
    });
    api.show_dialog(player, &dialog.to_string())?;

实体事件只有主体快照时先用 run_on_entity 按 UUID 调度。下面的 entity 是任务回调传回的当前句柄：

    let helmet = api.new_item(api.registry_id(abi::REGISTRY_ITEM, "minecraft:iron_helmet")?, 1)?;
    api.write_slot(abi::DataTarget::entity(entity), 103, helmet)?;
    api.set_entity_ai(entity, false)?;

恢复 AI 用 true。若只想禁止攻击某人，保持 AI 开启，在 TargetChange 中检查主体与拟定目标，按需取消。

两套 SDK 均可用。area 为已持有的半开选区，from 和 to 是同维度的 abi::Location。超出预算要处理 REFUSED，缺少区块要处理 NOT_OWNED。

    let kind = api.registry_id(abi::REGISTRY_ENTITY_TYPE, "minecraft:zombie")?;
    let nearby = api.entities_in(area, Some(kind))?;
    if let Some(hit) = api.raycast_entity(from, to, entity)? {
        let in_area = nearby.iter().any(|row| row.entity == hit.subject.entity);
    }

普通僵尸的目标。下面是独立示例，entity 和 player 是当前持有的僵尸和生存玩家句柄：

    let target_uuid = api.player(player)?.uuid;
    api.set_entity_target(entity, target_uuid)?;
    if let Some(target) = api.entity_target(entity)? {
        if target.kind == abi::ATTACK_TARGET_PLAYER && target.entity == player {
            api.clear_entity_target(entity)?;
        }
    }

重复设置不触发 TargetChange。清除也允许否决，REFUSED 保留原目标。不要在事件 45 里直接调用这三个接口，该回调只有主体快照。跨岛返回 NOT_OWNED，目标不存在或死亡返回 NOT_FOUND。WASM 和原生都可监听、否决和主动读写目标。

## Native Rust — 属性与伤害

持有目标岛的回调中，给生物加 12 点生命上限并设置头盔基础掉率。临时加成以插件和键区分，重复调用更新原加成。

    let target = abi::DataTarget::entity(entity);
    let id = api.registry_id(abi::REGISTRY_ATTRIBUTE, "minecraft:max_health")?;
    let bonus = abi::AttributeModifier { amount: 12.0, operation: abi::MODIFIER_ADD };
    api.set_attribute_modifier(target, id, "elite", bonus)?;
    api.set_equipment_drop_chance(entity, abi::EQUIP_HEAD, 0.25)?;

在 PLAYER_HURT 或 ENTITY_HURT 普通监听器中对可编辑伤害减半。event_damage 包含前序监听器提交的改动，事件里的 amount 保留原始量。

    let source = api.damage_source()?;
    if source.editable != 0 {
        api.set_event_damage(api.event_damage()? * 0.5)?;
    }

181–204 是两套 SDK 共享的只读通知，只报告相邻两次刻末采样的差异。首次观察建立基线。装备和手持物只比较种类、数量。用 run_on_entity 或 run_on_player 调度写操作。运行 cargo test --locked -p bamboo-plugin-test --test combat 验证示例。

## Native Rust — 巡逻、世界与跨插件服务

在目标岛上设置返航点并登记一个间隔 5 刻的目标。on_task 的首参为生物句柄，按 user 区分目标和其他任务。优先级数字越小越优先，只有获选目标进入回调。

    api.set_home(entity, api.entity_subject(entity)?.location)?;
    api.add_goal(entity, 2, 5, 42)?;
    api.navigate_to(entity, point, 1.1, 0, 220)?;

读取 navigation 的 state、next、nodes 判断进度。每岛每刻最多 16 次搜索。时间、天气和边界由主控排队应用，下一刻再读。hide_from 和 show_to 只改指定观察者的实体追踪规则，多个插件各自撤销自己的隐藏标记。

服务在 on_enable 注册。service_request 返回请求号，提供者在后续任务中 service_next 领取、校验 service_sender、处理 service_payload 后 service_reply。调用方用 service_response 查询，service_cancel 释放。未答复是 UNAVAILABLE，过期是 NOT_FOUND。

经济操作使用最小整数单位和非零 UUID。只有提供者和它准许的插件能写。重复提交必须使用同一业务请求号和完全相同的参数。信箱请求号不跨重启，不能作为持久订单号。转账和物品发放要分别核对。运行 cargo test --locked -p bamboo-plugin-test --test navigation --test services --test economy 验证这几组示例。

## WASM Rust

先安装 wasm_host。新建 Rust 库 greeter，设置 [lib] crate-type = ["cdylib"]，依赖 bamboo-wasm 指向 plugins/wasm-host/sdk。
执行 rustup target add wasm32-wasip2 和 cargo build --release --target wasm32-wasip2。
把 greeter.wasm 放入服务端 plugins/wasm_host/plugins/，文件名与 MANIFEST 的 ID 一致。以下示例来自 docs/plugin-guide.md：

\`\`\`rust
${guest.trim()}
\`\`\``;
  const host = `# Bamboo ${abi} — 宿主接口 / Host API

按 BambooHostTable 字段名索引。示例是原生 Rust 调用片段。WASM 只使用明确列出的 WASM 签名与 WIT 导入。
以下两个导入只用于回调，不单独计入宿主接口。
${suggestion}
${reply}
以下导入存组件自己的数据，Rust 里是 Shared、Counter 和 kv，原生接口没有。
${data.join("\n")}

${methods.map(methodText).join("\n\n")}`;
  const eventList = `# Bamboo ${abi} — 事件 / Events

每条事件分别列出组件 WIT 记录与原生 C ABI 字段。组件用 event.deny_login(reason) 和 event.set_server_list(json) 回复网络请求，不能直接访问 C 指针。

${events.map(eventText).join("\n\n")}`;
  return {
    "llms.txt": index, "ai/examples.txt": examples, "ai/api.txt": host, "ai/events.txt": eventList,
    "llms-full.txt": [index, examples, host, eventList].join("\n\n"),
  };
}
