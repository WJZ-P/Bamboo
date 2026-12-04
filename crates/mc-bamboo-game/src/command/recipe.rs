//! `/recipe`：官方 `RecipeCommand`。
//!
//! `give|take <targets> <recipe>|*` 往目标玩家的配方书里加 / 删配方（`ServerRecipeBook.addRecipes`
//! / `removeRecipes`，见 [`crate::recipe_book`]）。`*` 是全部可学的配方。每名玩家记的是这次
//! 变化的配方显示条目数；一个都没变报 `commands.recipe.give.failed` / `take.failed`，返回总数。
//! 特殊配方和不存在的配方报 `recipe.notFound`。
//!
//! `/recipe`: official `RecipeCommand`. `give|take <targets> <recipe>|*` adds to / removes
//! from the target players' recipe books (`ServerRecipeBook.addRecipes` / `removeRecipes`,
//! see [`crate::recipe_book`]); `*` is every learnable recipe. Each player is tracked with
//! the display entry count of the recipes that changed; no change at all fails with
//! `commands.recipe.give.failed` / `take.failed`; the result is the total. Special and
//! unknown recipes fail with `recipe.notFound`.

use mc_bamboo_command::{ParsedCommand, Value};
use mc_bamboo_data::Recipe;
use mc_bamboo_protocol::text::{Component, TranslateArg};

use crate::command::CommandWorld;
use crate::{
    command::{
        feedback::{self, CommandFail, fail, fail_with},
        response::Tracker,
        select, source,
    },
    global_port::GlobalPort,
    inbound::PlayerId,
    recipe_book,
    region::Region,
};

/// 官方 `ResourceKeyArgument.getRecipe`：配方要存在且不是特殊配方。
///
/// Official `ResourceKeyArgument.getRecipe`: the recipe must exist and not be special.
fn recipes<'a>(
    manager: &mc_bamboo_recipes::RecipeManager<'a>,
    parsed: &ParsedCommand,
) -> Result<Vec<&'a Recipe<'a>>, CommandFail> {
    let Some(id) = parsed.get("recipe").and_then(Value::as_str) else {
        return Ok(manager
            .all()
            .iter()
            .filter(|r| !recipe_book::is_special(r))
            .collect());
    };
    match manager
        .recipe(id)
        .filter(|recipe| !recipe_book::is_special(recipe))
    {
        Some(recipe) => Ok(vec![recipe]),
        None => Err(fail_with(
            "recipe.notFound",
            [TranslateArg::from(id.to_owned())],
        )),
    }
}

fn change(
    region: &mut Region,
    id: PlayerId,
    parsed: &ParsedCommand,
    give: bool,
) -> Result<(), CommandFail> {
    let selector = parsed
        .get("targets")
        .and_then(Value::as_entity)
        .ok_or_else(|| fail("command.failed"))?;
    let targets = select::players(region, id, source::level(region, id), selector)?;
    let source = region.global.data.recipe_source();
    let recipes = recipes(source.manager(), parsed)?;
    let mut tracker = Tracker::new();
    for target in targets {
        let changed = if give {
            recipe_book::add_recipes(region, target, recipes.iter().copied())
        } else {
            recipe_book::remove_recipes(region, target, recipes.iter().copied())
        };
        tracker.track(target, changed);
    }
    let (failed, single, multiple) = if give {
        (
            "commands.recipe.give.failed",
            "commands.recipe.give.success.single",
            "commands.recipe.give.success.multiple",
        )
    } else {
        (
            "commands.recipe.take.failed",
            "commands.recipe.take.success.single",
            "commands.recipe.take.success.multiple",
        )
    };
    let message = match tracker.non_zero() {
        (_, 0) => return Err(fail(failed)),
        (Some(&only), _) => Component::translate(
            single,
            [
                TranslateArg::from(tracker.total()),
                source::display_name(region, select::Target::Player(only))
                    .unwrap_or_else(|| Component::text(""))
                    .into(),
            ],
        ),
        (None, count) => Component::translate(
            multiple,
            [
                TranslateArg::from(tracker.total()),
                TranslateArg::from(count),
            ],
        ),
    };
    feedback::success(region, id, message, true);
    feedback::set_result(tracker.total());
    Ok(())
}

/// `/recipe give <targets> <recipe>|*`。
pub(crate) fn give(
    _port: &mut GlobalPort<'_>,
    region: &mut CommandWorld<'_>,
    id: PlayerId,
    parsed: &ParsedCommand,
) -> Result<(), CommandFail> {
    change(region, id, parsed, true)
}

/// `/recipe take <targets> <recipe>|*`。
pub(crate) fn take(
    _port: &mut GlobalPort<'_>,
    region: &mut CommandWorld<'_>,
    id: PlayerId,
    parsed: &ParsedCommand,
) -> Result<(), CommandFail> {
    change(region, id, parsed, false)
}

#[cfg(test)]
mod tests;
