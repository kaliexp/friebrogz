//! `chrome.alarms`: scheduling and persistence. Times are wall-clock milliseconds since the
//! Unix epoch, so alarms survive a browser restart. The caller passes the current time.

use std::collections::BTreeMap;

use serde_json::{Value, json};

/// Shortest delay or period of an installed (packed) extension, as in Chrome 120+.
pub const MIN_PACKED_MS: u64 = 30_000;
/// Shortest delay or period of an unpacked extension.
pub const MIN_UNPACKED_MS: u64 = 1_000;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Alarm {
    pub name: String,
    pub scheduled_ms: u64,
    pub period_ms: Option<u64>,
}

impl Alarm {
    /// The `Alarm` object extensions see.
    pub fn to_json(&self) -> Value {
        let mut v = json!({ "name": self.name, "scheduledTime": self.scheduled_ms });
        if let Some(p) = self.period_ms {
            v["periodInMinutes"] = json!(p as f64 / 60_000.0);
        }
        v
    }
}

#[derive(Debug)]
pub struct Alarms {
    min_ms: u64,
    list: BTreeMap<String, Alarm>,
    dirty: bool,
}

fn minutes_to_ms(v: &Value, what: &str) -> Result<Option<u64>, String> {
    match v {
        Value::Null => Ok(None),
        Value::Number(n) => match n.as_f64() {
            Some(m) if m.is_finite() && m >= 0.0 => Ok(Some((m * 60_000.0).round() as u64)),
            _ => Err(format!("Invalid value for {what}")),
        },
        _ => Err(format!("Invalid value for {what}")),
    }
}

impl Alarms {
    pub fn new(min_ms: u64) -> Alarms {
        Alarms { min_ms, list: BTreeMap::new(), dirty: false }
    }

    /// Restores alarms saved by [`Alarms::to_json`]; malformed entries are skipped.
    pub fn load(min_ms: u64, saved: &Value) -> Alarms {
        let mut alarms = Alarms::new(min_ms);
        for a in saved.as_array().into_iter().flatten() {
            let (Some(name), Some(at)) = (
                a.get("name").and_then(Value::as_str),
                a.get("scheduledTime").and_then(Value::as_u64),
            ) else {
                continue;
            };
            let period_ms = a.get("periodMs").and_then(Value::as_u64).filter(|p| *p > 0);
            alarms
                .list
                .insert(name.to_owned(), Alarm { name: name.to_owned(), scheduled_ms: at, period_ms });
        }
        alarms
    }

    pub fn to_json(&self) -> Value {
        Value::Array(
            self.list
                .values()
                .map(|a| {
                    json!({ "name": a.name, "scheduledTime": a.scheduled_ms, "periodMs": a.period_ms })
                })
                .collect(),
        )
    }

    pub fn take_dirty(&mut self) -> bool {
        std::mem::take(&mut self.dirty)
    }

    /// `alarms.create([name], alarmInfo)`; an alarm with the same name is replaced.
    pub fn create(&mut self, name: &str, info: &Value, now_ms: u64) -> Result<(), String> {
        let when = match info.get("when") {
            None | Some(Value::Null) => None,
            Some(Value::Number(n)) => match n.as_f64() {
                Some(w) if w.is_finite() && w >= 0.0 => Some(w as u64),
                _ => return Err("Invalid value for when".into()),
            },
            Some(_) => return Err("Invalid value for when".into()),
        };
        let delay = minutes_to_ms(info.get("delayInMinutes").unwrap_or(&Value::Null), "delayInMinutes")?;
        let period = minutes_to_ms(info.get("periodInMinutes").unwrap_or(&Value::Null), "periodInMinutes")?;
        if when.is_some() && delay.is_some() {
            return Err("Cannot set both when and delayInMinutes.".into());
        }
        if when.is_none() && delay.is_none() && period.is_none() {
            return Err("Must set at least one of when, delayInMinutes, or periodInMinutes.".into());
        }
        if period == Some(0) {
            return Err("periodInMinutes must be greater than zero.".into());
        }
        let period_ms = period.map(|p| p.max(self.min_ms));
        let scheduled_ms = match (when, delay, period_ms) {
            (Some(w), _, _) => w,
            (None, Some(d), _) => now_ms + d.max(self.min_ms),
            (None, None, Some(p)) => now_ms + p,
            (None, None, None) => unreachable!("checked above"),
        };
        self.list.insert(
            name.to_owned(),
            Alarm { name: name.to_owned(), scheduled_ms, period_ms },
        );
        self.dirty = true;
        Ok(())
    }

    pub fn get(&self, name: &str) -> Option<&Alarm> {
        self.list.get(name)
    }

    pub fn all(&self) -> Vec<&Alarm> {
        self.list.values().collect()
    }

    pub fn clear(&mut self, name: &str) -> bool {
        let removed = self.list.remove(name).is_some();
        self.dirty |= removed;
        removed
    }

    pub fn clear_all(&mut self) -> bool {
        let had = !self.list.is_empty();
        self.list.clear();
        self.dirty |= had;
        had
    }

    /// Removes and returns the alarms that are due. A periodic alarm is rescheduled on its own
    /// phase after `now_ms`, so missed periods fire once.
    pub fn due(&mut self, now_ms: u64) -> Vec<Alarm> {
        let mut fired = Vec::new();
        let mut gone = Vec::new();
        for a in self.list.values_mut() {
            if a.scheduled_ms > now_ms {
                continue;
            }
            fired.push(a.clone());
            match a.period_ms {
                Some(p) => a.scheduled_ms += ((now_ms - a.scheduled_ms) / p + 1) * p,
                None => gone.push(a.name.clone()),
            }
        }
        for name in gone {
            self.list.remove(&name);
        }
        if !fired.is_empty() {
            self.dirty = true;
        }
        fired.sort_by_key(|a| a.scheduled_ms);
        fired
    }

    pub fn next_due(&self) -> Option<u64> {
        self.list.values().map(|a| a.scheduled_ms).min()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: u64 = 1_000_000;

    fn alarms() -> Alarms {
        Alarms::new(MIN_UNPACKED_MS)
    }

    #[test]
    fn delay_when_and_period_schedule_the_first_fire() {
        let mut a = alarms();
        a.create("d", &json!({"delayInMinutes": 2}), NOW).unwrap();
        a.create("w", &json!({"when": NOW + 5}), NOW).unwrap();
        a.create("p", &json!({"periodInMinutes": 1}), NOW).unwrap();
        a.create("dp", &json!({"delayInMinutes": 0.5, "periodInMinutes": 1}), NOW).unwrap();
        assert_eq!(a.get("d").unwrap().scheduled_ms, NOW + 120_000);
        assert_eq!(a.get("w").unwrap().scheduled_ms, NOW + 5);
        assert_eq!(a.get("p").unwrap().scheduled_ms, NOW + 60_000, "first fire after one period");
        assert_eq!(a.get("dp").unwrap().scheduled_ms, NOW + 30_000);
        assert_eq!(a.get("dp").unwrap().period_ms, Some(60_000));
        assert_eq!(a.get("d").unwrap().period_ms, None);
    }

    #[test]
    fn invalid_infos_are_rejected_with_chromes_messages() {
        let mut a = alarms();
        assert_eq!(
            a.create("x", &json!({"when": 5, "delayInMinutes": 1}), NOW).unwrap_err(),
            "Cannot set both when and delayInMinutes."
        );
        assert!(a.create("x", &json!({}), NOW).unwrap_err().starts_with("Must set at least one"));
        assert!(a.create("x", &json!({"periodInMinutes": 0}), NOW).is_err());
        assert!(a.create("x", &json!({"delayInMinutes": -1}), NOW).is_err());
        assert!(a.create("x", &json!({"delayInMinutes": "soon"}), NOW).is_err());
        assert!(a.all().is_empty());
        assert!(!a.take_dirty());
    }

    #[test]
    fn minimum_delay_depends_on_packaging() {
        let mut packed = Alarms::new(MIN_PACKED_MS);
        packed.create("a", &json!({"delayInMinutes": 0.01}), NOW).unwrap();
        assert_eq!(packed.get("a").unwrap().scheduled_ms, NOW + 30_000);
        let mut unpacked = alarms();
        unpacked.create("a", &json!({"delayInMinutes": 0.01}), NOW).unwrap();
        assert_eq!(unpacked.get("a").unwrap().scheduled_ms, NOW + 1_000);
    }

    #[test]
    fn one_shot_alarms_fire_once_in_order() {
        let mut a = alarms();
        a.create("late", &json!({"when": NOW + 20}), NOW).unwrap();
        a.create("early", &json!({"when": NOW + 10}), NOW).unwrap();
        a.create("future", &json!({"when": NOW + 1000}), NOW).unwrap();
        assert!(a.due(NOW + 9).is_empty());
        let fired = a.due(NOW + 25);
        assert_eq!(fired.iter().map(|x| x.name.as_str()).collect::<Vec<_>>(), ["early", "late"]);
        assert!(a.due(NOW + 25).is_empty());
        assert_eq!(a.next_due(), Some(NOW + 1000));
        assert!(a.get("early").is_none());
    }

    #[test]
    fn periodic_alarms_keep_their_phase_and_skip_missed_periods() {
        let mut a = alarms();
        a.create("p", &json!({"delayInMinutes": 1, "periodInMinutes": 1}), NOW).unwrap();
        let first = a.due(NOW + 60_000);
        assert_eq!(first[0].scheduled_ms, NOW + 60_000);
        assert_eq!(a.get("p").unwrap().scheduled_ms, NOW + 120_000);
        // The browser slept through three periods: one fire, next one on the original phase.
        let late = a.due(NOW + 120_000 + 3 * 60_000 + 5);
        assert_eq!(late.len(), 1);
        assert_eq!(a.get("p").unwrap().scheduled_ms, NOW + 120_000 + 4 * 60_000);
    }

    #[test]
    fn replace_get_clear() {
        let mut a = alarms();
        a.create("x", &json!({"delayInMinutes": 1}), NOW).unwrap();
        a.create("x", &json!({"delayInMinutes": 5}), NOW).unwrap();
        assert_eq!(a.all().len(), 1);
        assert_eq!(a.get("x").unwrap().scheduled_ms, NOW + 300_000);
        a.create("", &json!({"delayInMinutes": 1}), NOW).unwrap();
        assert!(a.get("").is_some(), "the default name is the empty string");
        assert!(a.clear("x"));
        assert!(!a.clear("x"));
        assert!(a.clear_all());
        assert!(!a.clear_all());
        assert!(a.all().is_empty());
    }

    #[test]
    fn alarm_object_shape() {
        let mut a = alarms();
        a.create("p", &json!({"periodInMinutes": 1.5}), NOW).unwrap();
        a.create("o", &json!({"when": NOW + 1}), NOW).unwrap();
        assert_eq!(
            a.get("p").unwrap().to_json(),
            json!({"name": "p", "scheduledTime": NOW + 90_000, "periodInMinutes": 1.5})
        );
        assert_eq!(a.get("o").unwrap().to_json(), json!({"name": "o", "scheduledTime": NOW + 1}));
    }

    #[test]
    fn alarms_survive_a_restart_and_overdue_ones_fire_at_once() {
        let mut a = alarms();
        a.create("once", &json!({"when": NOW + 10}), NOW).unwrap();
        a.create("every", &json!({"delayInMinutes": 1, "periodInMinutes": 1}), NOW).unwrap();
        a.create("later", &json!({"delayInMinutes": 60}), NOW).unwrap();
        assert!(a.take_dirty());
        let saved = a.to_json();

        let mut back = Alarms::load(MIN_UNPACKED_MS, &saved);
        assert_eq!(back.all().len(), 3);
        // Restart ten minutes later.
        let restart = NOW + 600_000;
        let fired = back.due(restart);
        assert_eq!(fired.iter().map(|x| x.name.as_str()).collect::<Vec<_>>(), ["once", "every"]);
        assert_eq!(back.get("every").unwrap().scheduled_ms, NOW + 660_000);
        assert!(back.get("once").is_none());
        assert_eq!(back.get("later").unwrap().scheduled_ms, NOW + 3_600_000);
    }

    #[test]
    fn corrupt_saved_state_is_ignored() {
        let saved = json!([{"name": "ok", "scheduledTime": 5}, {"scheduledTime": 5}, {"name": 3}, "x", {"name": "zero", "scheduledTime": 1, "periodMs": 0}]);
        let a = Alarms::load(MIN_UNPACKED_MS, &saved);
        assert_eq!(a.all().iter().map(|x| x.name.as_str()).collect::<Vec<_>>(), ["ok", "zero"]);
        assert_eq!(a.get("zero").unwrap().period_ms, None);
        assert_eq!(Alarms::load(MIN_UNPACKED_MS, &json!("nope")).all().len(), 0);
    }
}
