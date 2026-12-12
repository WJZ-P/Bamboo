//! 按持有者名字分成有序页，快照共享页和每个持有者的分数。
//! 通配符和首次显示目标时的包都要保留原有的名字顺序。
//!
//! Snapshots share sorted pages and individual holders' scores. Wildcards
//! and the initial packets for a displayed objective need the same name order.

use std::{collections::BTreeMap, sync::Arc};

use super::Score;

type Row = BTreeMap<String, Score>;
type Page = Vec<(Arc<str>, Arc<Row>)>;
const PAGE_SIZE: usize = 64;

#[derive(Clone, Debug, Default)]
pub(super) struct Scores {
    pages: Vec<Arc<Page>>,
}

impl Scores {
    fn page(&self, name: &str) -> usize {
        self.pages
            .partition_point(|page| page.last().is_some_and(|(last, _)| last.as_ref() < name))
    }

    fn locate(&self, name: &str) -> Option<(usize, usize)> {
        let page = self.page(name);
        let index = self
            .pages
            .get(page)?
            .binary_search_by(|(key, _)| key.as_ref().cmp(name))
            .ok()?;
        Some((page, index))
    }

    pub(super) fn get(&self, name: &str) -> Option<&Row> {
        let (page, index) = self.locate(name)?;
        Some(&self.pages[page][index].1)
    }

    pub(super) fn get_mut(&mut self, name: &str) -> Option<&mut Row> {
        let (page, index) = self.locate(name)?;
        Some(self.row_mut(page, index))
    }

    pub(super) fn get_or_insert(&mut self, name: &str) -> &mut Row {
        if self.pages.is_empty() {
            self.pages.push(Arc::default());
        }
        let mut at = self.page(name).min(self.pages.len() - 1);
        let mut index = match self.pages[at].binary_search_by(|(key, _)| key.as_ref().cmp(name)) {
            Ok(index) => return self.row_mut(at, index),
            Err(index) => index,
        };
        let page = Arc::make_mut(&mut self.pages[at]);
        page.insert(index, (Arc::from(name), Arc::default()));
        if page.len() > PAGE_SIZE {
            let right = page.split_off(PAGE_SIZE / 2);
            self.pages.insert(at + 1, Arc::new(right));
            if index >= PAGE_SIZE / 2 {
                index -= PAGE_SIZE / 2;
                at += 1;
            }
        }
        self.row_mut(at, index)
    }

    fn row_mut(&mut self, at: usize, index: usize) -> &mut Row {
        let page = Arc::make_mut(&mut self.pages[at]);
        Arc::make_mut(&mut page[index].1)
    }

    pub(super) fn remove(&mut self, name: &str) -> bool {
        let Some((at, index)) = self.locate(name) else {
            return false;
        };
        let page = Arc::make_mut(&mut self.pages[at]);
        page.remove(index);
        if page.is_empty() {
            self.pages.remove(at);
        }
        true
    }

    pub(super) fn remove_objective(&mut self, name: &str) {
        self.pages.retain_mut(|page| {
            if page.iter().any(|(_, row)| row.contains_key(name)) {
                Arc::make_mut(page).retain_mut(|(_, row)| {
                    if row.contains_key(name) {
                        Arc::make_mut(row).remove(name);
                    }
                    !row.is_empty()
                });
            }
            !page.is_empty()
        });
    }

    pub(super) fn iter(&self) -> impl Iterator<Item = (&str, &Row)> {
        self.pages
            .iter()
            .flat_map(|page| page.iter().map(|(name, row)| (name.as_ref(), row.as_ref())))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn score_pages_preserve_order_and_isolate_snapshots() {
        let mut scores = Scores::default();
        let mut expected = BTreeMap::new();
        for i in 0..4096 {
            let n = (i * 257) % 4096;
            let name = format!("p{n}");
            let row = scores.get_or_insert(&name);
            let mut score = Score::new();
            score.value = n;
            row.insert("a".into(), score);
            if n % 2 == 0 {
                row.insert("b".into(), Score::new());
            }
            expected.insert(name, n);
        }
        let prior = scores.clone();
        let ((), count) = crate::alloc_count::allocations(|| {
            scores.get_or_insert("p2048").get_mut("a").unwrap().value = -1;
        });
        assert!(count <= 8, "{count} allocations for one shared row");
        assert_eq!(scores.get("p2048").unwrap()["a"].value, -1);
        for name in expected.keys().take(2048) {
            assert!(scores.remove(name));
            assert!(!scores.remove(name));
        }
        scores.remove_objective("a");
        let kept: Vec<_> = scores
            .iter()
            .map(|(name, row)| {
                assert_eq!(row.len(), 1);
                assert!(row.contains_key("b"));
                name
            })
            .collect();
        assert_eq!(
            kept,
            expected
                .iter()
                .skip(2048)
                .filter(|(_, n)| **n % 2 == 0)
                .map(|(name, _)| name)
                .collect::<Vec<_>>()
        );
        assert_eq!(
            prior
                .iter()
                .map(|(name, row)| (name.to_owned(), row["a"].value))
                .collect::<Vec<_>>(),
            expected.into_iter().collect::<Vec<_>>()
        );
        scores.remove_objective("b");
        assert!(scores.pages.is_empty());
        scores.get_or_insert("new").insert("c".into(), Score::new());
        assert!(scores.get("new").is_some());
    }
}
