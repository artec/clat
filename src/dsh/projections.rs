use serde::Deserialize;
use serde_json::Value;
use std::collections::BTreeMap;

#[derive(Clone, Debug, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Baseline {
    pub(crate) as_of_seq: i64,
    pub(crate) values: BTreeMap<String, Value>,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
pub(crate) struct Change {
    pub(crate) key: String,
    pub(crate) val: Value,
}

#[derive(Default)]
pub(crate) struct Projections {
    cut: Option<i64>,
    values: BTreeMap<String, (i64, Value)>,
}

impl Projections {
    pub(crate) fn apply_baseline(&mut self, baseline: Baseline) {
        let seq = baseline.as_of_seq;
        if self.cut.is_some_and(|cut| cut >= seq) {
            return;
        }
        self.values.retain(|_, (current, _)| *current > seq);
        for (key, value) in baseline.values {
            self.values.entry(key).or_insert((seq, value));
        }
        self.cut = Some(seq);
    }

    pub(crate) fn apply_changes(&mut self, seq: i64, changes: Vec<Change>) {
        if self.cut.is_some_and(|cut| cut >= seq) {
            return;
        }
        for change in changes {
            if self
                .values
                .get(&change.key)
                .is_none_or(|(current, _)| *current < seq)
            {
                self.values.insert(change.key, (seq, change.val));
            }
        }
    }

    pub(crate) fn seq_of(&self, key: &str) -> Option<i64> {
        self.values.get(key).map(|(seq, _)| *seq)
    }

    pub(crate) fn get(&self, key: &str) -> Option<&Value> {
        self.values.get(key).map(|(_, value)| value)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn sparse_and_late_baselines_keep_newer_values_and_remove_absent_old_keys() {
        let mut projections = Projections::default();
        let baseline = |seq, values| Baseline {
            as_of_seq: seq,
            values,
        };
        projections.apply_baseline(baseline(1, BTreeMap::from([("old".into(), json!(true))])));
        projections.apply_changes(
            4,
            vec![Change {
                key: "plan".into(),
                val: json!(true),
            }],
        );
        projections.apply_baseline(baseline(3, BTreeMap::from([("plan".into(), json!(false))])));
        projections.apply_changes(
            2,
            vec![Change {
                key: "old".into(),
                val: json!(true),
            }],
        );
        projections.apply_changes(
            5,
            vec![Change {
                key: "goal".into(),
                val: Value::Null,
            }],
        );
        assert_eq!(projections.get("plan"), Some(&json!(true)));
        assert_eq!(projections.get("old"), None);
        assert_eq!(projections.get("goal"), Some(&Value::Null));
    }
}
