//! 背包里有什么能拿来合成：官方 `StackedItemContents` / `StackedContents` 和它的
//! `RecipePicker`（二分图上找增广路的配料选择）。
//!
//! 官方的物品表是 `Reference2IntOpenHashMap`，按身份哈希迭代，先试哪种物品每次启动都不一样：
//! 背包里有几种都能用的物品（橡木板和白桦木板）时，官方摆哪一种是随机的。这里固定按第一次
//! 记账的先后（物品栏槽位顺序，再到合成格），玩家看到的仍是“摆了其中一种”。
//!
//! What the inventory can craft with: official `StackedItemContents` / `StackedContents`
//! and its `RecipePicker` (augmenting paths on the ingredient–item bipartite graph). The
//! official item table is a `Reference2IntOpenHashMap` iterated by identity hash, so which
//! item it tries first changes every launch: with several usable items (oak and birch
//! planks) vanilla's choice is random. Bamboo fixes the order of first accounting
//! (inventory slot order, then the grid); the player still sees one of them placed.

use mc_bamboo_data::Ingredient;

/// 官方 `StackedContents<Holder<Item>>`：物品 → 数量，按第一次记账的先后。
///
/// Official `StackedContents<Holder<Item>>`: item → amount, in order of first accounting.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct StackedContents {
    amounts: Vec<(i32, i32)>,
}

impl StackedContents {
    pub fn new() -> Self {
        Self::default()
    }

    /// 官方 `StackedContents.account`（`addTo`）。
    ///
    /// Official `StackedContents.account` (`addTo`).
    pub fn account(&mut self, item: i32, count: i32) {
        match self.amounts.iter_mut().find(|(key, _)| *key == item) {
            Some((_, amount)) => *amount = amount.wrapping_add(count),
            None => self.amounts.push((item, count)),
        }
    }

    fn amount(&self, item: i32) -> i32 {
        self.amounts
            .iter()
            .find(|(key, _)| *key == item)
            .map_or(0, |(_, amount)| *amount)
    }

    fn add(&mut self, item: i32, count: i32) {
        self.account(item, count);
    }

    /// 官方 `tryPick`：每个原料能不能各拿到 `amount` 个，能的话按原料顺序给出拿哪种物品。
    ///
    /// Official `tryPick`: whether every ingredient can get `amount` items, and if so which
    /// item each ingredient takes, in ingredient order.
    pub fn try_pick(&mut self, ingredients: &[Ingredient], amount: i32) -> Option<Vec<i32>> {
        Picker::new(self, ingredients).try_pick(amount, true)
    }

    /// 只问能不能（官方 `tryPick(..., null)`）。
    ///
    /// Only whether it can (official `tryPick(..., null)`).
    pub fn can_pick(&mut self, ingredients: &[Ingredient], amount: i32) -> bool {
        Picker::new(self, ingredients)
            .try_pick(amount, false)
            .is_some()
    }

    /// 官方 `tryPickAll`：二分出最多能做几份，不超过 `max`。
    ///
    /// Official `tryPickAll`: binary search the most sets craftable, at most `max`.
    pub fn try_pick_all(&mut self, ingredients: &[Ingredient], max: i32) -> i32 {
        let mut picker = Picker::new(self, ingredients);
        let mut low = 0_i32;
        let mut high = max
            .min(picker.contents.result_upper_bound(ingredients))
            .wrapping_add(1);
        loop {
            let mid = low.wrapping_add(high) / 2;
            if picker.try_pick(mid, false).is_some() {
                if high.wrapping_sub(low) <= 1 {
                    return mid;
                }
                low = mid;
            } else {
                high = mid;
            }
        }
    }

    /// 官方 `getResultUpperBound`：每个原料能用的物品里最多的那种有多少，再取最小。
    ///
    /// Official `getResultUpperBound`: per ingredient the largest amount among its usable
    /// items, then the minimum of those.
    fn result_upper_bound(&self, ingredients: &[Ingredient]) -> i32 {
        let mut result = i32::MAX;
        for ingredient in ingredients {
            let mut best = 0;
            let mut capped = false;
            for &(item, amount) in &self.amounts {
                if amount <= best {
                    continue;
                }
                if ingredient.test(item) {
                    best = amount;
                }
                if best >= result {
                    capped = true;
                    break;
                }
            }
            if capped {
                continue;
            }
            result = best;
            if result == 0 {
                break;
            }
        }
        result
    }
}

/// 官方 `StackedContents.RecipePicker`。位集拆成几张布尔表，语义不变。
///
/// Official `StackedContents.RecipePicker`, its bit set split into plain boolean tables.
struct Picker<'a> {
    contents: &'a mut StackedContents,
    ingredients: &'a [Ingredient<'a>],
    /// 至少有一个、并且有原料要的物品，按记账先后。
    ///
    /// Items with a positive amount that some ingredient wants, in accounting order.
    items: Vec<i32>,
    visited_ingredients: Vec<bool>,
    visited_items: Vec<bool>,
    satisfied: Vec<bool>,
    /// `[item * ingredients + ingredient]`。
    connections: Vec<bool>,
    assigned: Vec<bool>,
    path: Vec<usize>,
}

impl<'a> Picker<'a> {
    fn new(contents: &'a mut StackedContents, ingredients: &'a [Ingredient<'a>]) -> Self {
        let items: Vec<i32> = contents
            .amounts
            .iter()
            .filter(|(item, amount)| {
                *amount > 0 && ingredients.iter().any(|ingredient| ingredient.test(*item))
            })
            .map(|(item, _)| *item)
            .collect();
        let width = ingredients.len();
        let mut connections = vec![false; items.len() * width];
        for (index, ingredient) in ingredients.iter().enumerate() {
            for (item_index, &item) in items.iter().enumerate() {
                if ingredient.test(item) {
                    connections[item_index * width + index] = true;
                }
            }
        }
        Self {
            assigned: vec![false; connections.len()],
            connections,
            visited_ingredients: vec![false; width],
            visited_items: vec![false; items.len()],
            satisfied: vec![false; width],
            path: Vec::new(),
            contents,
            ingredients,
            items,
        }
    }

    fn cell(&self, item: usize, ingredient: usize) -> usize {
        item * self.ingredients.len() + ingredient
    }

    fn try_pick(&mut self, amount: i32, output: bool) -> Option<Vec<i32>> {
        if amount <= 0 {
            return Some(Vec::new());
        }
        let mut satisfied = 0;
        while let Some(path) = self.try_assigning_new_item(amount) {
            let first = self.items[path[0]];
            self.contents.add(first, -amount);
            let last = path[path.len() - 1];
            self.satisfied[last] = true;
            satisfied += 1;
            for step in 0..path.len() - 1 {
                if step % 2 == 0 {
                    let cell = self.cell(path[step], path[step + 1]);
                    self.assigned[cell] = true;
                } else {
                    let cell = self.cell(path[step + 1], path[step]);
                    self.assigned[cell] = false;
                }
            }
        }
        let ok = satisfied == self.ingredients.len();
        self.visited_ingredients.fill(false);
        self.visited_items.fill(false);
        self.satisfied.fill(false);
        let mut picked = Vec::new();
        for ingredient in 0..self.ingredients.len() {
            for item in 0..self.items.len() {
                let cell = self.cell(item, ingredient);
                if self.assigned[cell] {
                    self.assigned[cell] = false;
                    self.contents.add(self.items[item], amount);
                    if ok && output {
                        picked.push(self.items[item]);
                    }
                    break;
                }
            }
        }
        ok.then_some(picked)
    }

    fn try_assigning_new_item(&mut self, amount: i32) -> Option<Vec<usize>> {
        self.visited_ingredients.fill(false);
        self.visited_items.fill(false);
        for item in 0..self.items.len() {
            if self.contents.amount(self.items[item]) >= amount
                && let Some(path) = self.find_new_item_assignment_path(item)
            {
                return Some(path);
            }
        }
        None
    }

    /// 官方 `findNewItemAssignmentPath`：路径在物品和原料之间交替，偶数位是物品。
    ///
    /// Official `findNewItemAssignmentPath`: the path alternates items and ingredients;
    /// even positions are items.
    fn find_new_item_assignment_path(&mut self, item: usize) -> Option<Vec<usize>> {
        self.path.clear();
        self.visited_items[item] = true;
        self.path.push(item);
        while !self.path.is_empty() {
            let len = self.path.len();
            let last = self.path[len - 1];
            if (len - 1).is_multiple_of(2) {
                for ingredient in 0..self.ingredients.len() {
                    let cell = self.cell(last, ingredient);
                    if !self.visited_ingredients[ingredient]
                        && self.connections[cell]
                        && !self.assigned[cell]
                    {
                        self.visited_ingredients[ingredient] = true;
                        self.path.push(ingredient);
                        break;
                    }
                }
            } else {
                if !self.satisfied[last] {
                    return Some(self.path.clone());
                }
                for next in 0..self.items.len() {
                    if !self.visited_items[next] && self.assigned[self.cell(next, last)] {
                        self.visited_items[next] = true;
                        self.path.push(next);
                        break;
                    }
                }
            }
            if self.path.len() == len {
                self.path.pop();
            }
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const A: i32 = 10;
    const B: i32 = 20;
    const C: i32 = 30;

    const ONLY_A: Ingredient = Ingredient {
        tag: None,
        items: &[A],
        order: &[A],
    };
    const A_OR_B: Ingredient = Ingredient {
        tag: None,
        items: &[A, B],
        order: &[A, B],
    };
    const ONLY_C: Ingredient = Ingredient {
        tag: None,
        items: &[C],
        order: &[C],
    };

    /// 两个原料都能用 A，一个只能用 A：A 不够时增广路把“A 或 B”挪到 B 上。
    ///
    /// Both ingredients accept A but one only A: with too little A the augmenting path
    /// moves "A or B" over to B.
    #[test]
    fn augmenting_path_reassigns_shared_items() {
        let mut contents = StackedContents::new();
        contents.account(A, 1);
        contents.account(B, 1);
        assert_eq!(contents.try_pick(&[A_OR_B, ONLY_A], 1), Some(vec![B, A]));
        // 数量没变。
        assert_eq!(contents.amount(A), 1);
        assert_eq!(contents.amount(B), 1);
        assert_eq!(contents.try_pick(&[A_OR_B, ONLY_A], 2), None);
        assert_eq!(contents.try_pick(&[ONLY_C], 1), None);
    }

    #[test]
    fn pick_all_finds_the_largest_amount() {
        let mut contents = StackedContents::new();
        contents.account(A, 64);
        contents.account(A, 6);
        contents.account(B, 3);
        // 每个原料整份只用一种物品：A 要同时供两个原料，70 / 2 = 35。
        assert_eq!(contents.try_pick_all(&[A_OR_B, ONLY_A], i32::MAX), 35);
        assert_eq!(contents.try_pick_all(&[A_OR_B, ONLY_A], 5), 5);
        assert_eq!(contents.try_pick_all(&[ONLY_C], i32::MAX), 0);
    }
}
