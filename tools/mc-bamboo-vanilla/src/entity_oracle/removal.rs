//! 枚举和覆盖表对照，逐个比较移除点和紧随的跟踪包。
//! Match the coverage table to the enum, then compare removals and following tracking updates.

use std::collections::BTreeSet;

use super::Report;

pub(super) const DOC: &str = include_str!("../../../../docs/entities.md");

#[derive(Default)]
pub(super) struct Coverage {
    pub(super) kinds: Vec<(String, bool, bool)>,
    cases: BTreeSet<(String, String)>,
}

impl Coverage {
    pub(super) fn record(&mut self, reason: &str, name: &str) {
        self.cases.insert((reason.to_owned(), name.to_owned()));
    }

    pub(super) fn check(&self, doc: &str) -> Result<(), String> {
        let section = doc
            .split_once("\n## 22. ")
            .ok_or("missing removal matrix")?
            .1
            .split("\n## ")
            .next()
            .unwrap_or_default();
        let mut kinds = Vec::new();
        let mut drivers = [BTreeSet::new(), BTreeSet::new()];
        for row in section.lines().filter(|line| line.starts_with("| `")) {
            let fields: Vec<_> = row.trim_matches('|').split('|').map(str::trim).collect();
            let [reason, destroy, save, _, _, exact, parallel] = fields.as_slice() else {
                return Err(format!("invalid removal row {row}"));
            };
            let reason = reason.trim_matches('`');
            let flag = |value: &str| {
                value
                    .parse::<bool>()
                    .map_err(|_| format!("invalid removal flag {value}"))
            };
            kinds.push((reason.to_owned(), flag(destroy)?, flag(save)?));
            for (driver, names) in drivers.iter_mut().zip([exact, parallel]) {
                for name in names.split_whitespace() {
                    let name = name.trim_matches('`');
                    if !driver.insert((reason.to_owned(), name.to_owned())) {
                        return Err(format!("duplicate removal case {reason} {name}"));
                    }
                }
            }
        }
        if kinds.is_empty() || kinds != self.kinds {
            return Err(format!(
                "removal reasons: official {:?}, documented {kinds:?}",
                self.kinds
            ));
        }
        for (label, cases) in ["exact", "parallel"].into_iter().zip(drivers) {
            if let Some(pair) = cases.symmetric_difference(&self.cases).next() {
                return Err(format!("removal matrix {label} differs at {pair:?}"));
            }
        }
        Ok(())
    }
}

impl Report {
    pub(super) fn removal(&mut self, name: &str, reason: &str, steps: &[Vec<String>]) {
        self.cases += 1;
        for threads in [0, 2] {
            let ours = mc_bamboo_game::entity_tracking::merge::replay_removal(name, threads);
            let label = format!("removal {name} threads={threads}");
            self.field(&label, "steps", steps.len(), ours.len());
            for (i, (expected, actual)) in steps.iter().zip(ours).enumerate() {
                self.compare_packets(&format!("{label} step {}", i + 1), expected, &actual);
            }
        }
        println!(
            "removal {name} {reason}: {} steps, {} packets",
            steps.len(),
            steps.iter().map(Vec::len).sum::<usize>()
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn removal_names_flags_and_each_driver_must_match() {
        let mut coverage = Coverage {
            kinds: vec![("KILLED".into(), true, false)],
            ..Default::default()
        };
        coverage.record("KILLED", "death");
        let doc = "\n## 22. table\n| `KILLED` | true | false | order | rows | `death` | `death` |";
        coverage.check(doc).unwrap();
        for (old, new) in [
            ("KILLED", "KILL"),
            ("true", "false"),
            ("false", "no"),
            ("death", "missing"),
            ("death` |", "death` `death` |"),
        ] {
            assert!(
                coverage.check(&doc.replacen(old, new, 1)).is_err(),
                "{old} {new}"
            );
        }
        assert!(
            coverage
                .check(&doc.replace("| `death` | `death` |", "| `death` | |"))
                .is_err()
        );
    }
}
