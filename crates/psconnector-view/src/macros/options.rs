//! What a macro lets the player choose before a run, such as how many of something to make: `"options"` in its
//! `macro.json`. The bar shows them, an AI may give them, and the macro gets them all as JSON in [`ENV`], which
//! `ps.option()` reads.
use serde_json::{Map, Value, json};

/// Where a macro finds the values, by key.
pub(crate) const ENV: &str = "PSCONNECTOR_OPTIONS";

const MOST: usize = 12;
const CHOICES: usize = 20;
/// Characters of a key, a label or a choice
const LONGEST: usize = 40;
const LARGEST: i64 = 1_000_000;

#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Kind {
    Number { min: i64, max: i64 },
    Choice(Vec<String>),
    Switch,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Opt {
    pub(crate) key: String,
    pub(crate) label: String,
    pub(crate) kind: Kind,
    default: Value,
}

/// A value for each key.
pub(crate) type Values = Map<String, Value>;

impl Opt {
    fn read(v: &Value) -> Result<Self, String> {
        let m = v.as_object().ok_or("each of \"options\" is an object")?;
        let key = text(&m.get("key").cloned().unwrap_or_default()).ok_or("an option needs a short \"key\"")?;
        let wrong = |what: &str| format!("option {key}: {what}");
        if let Some(other) = m.keys().find(|k| !["key", "label", "choices", "min", "max", "default"].contains(&&***k)) {
            return Err(wrong(&format!("there is no \"{other}\"")));
        }
        let label = match m.get("label") {
            None => key.clone(),
            Some(l) => text(l).ok_or_else(|| wrong("\"label\" is a short text"))?,
        };
        let default = m.get("default");
        let bounds = m.contains_key("min") || m.contains_key("max");
        let (kind, first) = if let Some(choices) = m.get("choices") {
            let all: Option<Vec<String>> = choices.as_array().and_then(|c| c.iter().map(text).collect());
            let all = all.filter(|c| (2..=CHOICES).contains(&c.len()) && !bounds);
            let all = all.ok_or_else(|| wrong("\"choices\" is a list of 2 to 20 short texts, without min and max"))?;
            if (1..all.len()).any(|i| all[..i].contains(&all[i])) {
                return Err(wrong("two choices are the same"));
            }
            let first = json!(all[0]);
            (Kind::Choice(all), first)
        } else if default.is_some_and(Value::is_boolean) && !bounds {
            (Kind::Switch, json!(false))
        } else if bounds || default.is_some_and(Value::is_number) {
            let bound = |name: &str, other: i64| match m.get(name) {
                None => Ok(other),
                Some(v) => whole(v).ok_or_else(|| wrong(&format!("\"{name}\" is a whole number up to a million"))),
            };
            let (min, max) = (bound("min", 0)?, bound("max", 999)?);
            if min >= max {
                return Err(wrong("\"min\" is not below \"max\""));
            }
            (Kind::Number { min, max }, json!(min))
        } else {
            return Err(wrong("it needs \"choices\", \"min\" and \"max\", or true or false as its \"default\""));
        };
        let mut opt = Self { key, label, kind, default: first };
        if let Some(default) = default {
            opt.default = opt.take(default)?;
        }
        Ok(opt)
    }

    /// `v` as a value of this option.
    fn take(&self, v: &Value) -> Result<Value, String> {
        let (taken, can) = match &self.kind {
            Kind::Number { min, max } => (
                whole(v).filter(|n| (min..=max).contains(&n)).map(Value::from),
                format!("a whole number, {min} to {max}"),
            ),
            Kind::Choice(all) => {
                let found = v.as_str().filter(|s| all.iter().any(|c| c == s));
                (found.map(Value::from), format!("one of {}", all.join(", ")))
            }
            Kind::Switch => (v.as_bool().map(Value::from), "true or false".into()),
        };
        taken.ok_or_else(|| format!("option {}: {v} is not {can}", self.key))
    }

    pub(crate) fn to_json(&self) -> Value {
        let mut v = json!({"key": self.key, "label": self.label, "default": self.default});
        match &self.kind {
            Kind::Number { min, max } => (v["min"], v["max"]) = (json!(min), json!(max)),
            Kind::Choice(all) => v["choices"] = json!(all),
            Kind::Switch => {}
        }
        v
    }
}

/// A short text on one line.
fn text(v: &Value) -> Option<String> {
    let s = v.as_str()?.trim();
    let fits = (1..=LONGEST).contains(&s.chars().count()) && !s.chars().any(char::is_control);
    fits.then(|| s.to_owned())
}

/// A whole number, also one written as 3.0.
fn whole(v: &Value) -> Option<i64> {
    let n = v.as_f64().filter(|n| n.fract() == 0.0 && n.abs() <= LARGEST as f64)?;
    Some(n as i64)
}

/// Reads `"options"`; none when it is not there.
pub(crate) fn read(v: &Value) -> Result<Vec<Opt>, String> {
    let list = match v {
        Value::Null => return Ok(Vec::new()),
        v => v.as_array().filter(|l| l.len() <= MOST).ok_or("\"options\" is a list of at most 12")?,
    };
    let all: Vec<Opt> = list.iter().map(Opt::read).collect::<Result<_, _>>()?;
    match (1..all.len()).find(|&i| all[..i].iter().any(|o| o.key == all[i].key)) {
        Some(i) => Err(format!("two options have the key {}", all[i].key)),
        None => Ok(all),
    }
}

pub(crate) fn defaults(options: &[Opt]) -> Values {
    options.iter().map(|o| (o.key.clone(), o.default.clone())).collect()
}

/// `values` with those in `given` in their place; each has to fit its option.
pub(crate) fn with(options: &[Opt], values: &Values, given: &Values) -> Result<Values, String> {
    let mut all = values.clone();
    for (key, v) in given {
        let Some(opt) = options.iter().find(|o| o.key == *key) else {
            let keys: Vec<_> = options.iter().map(|o| o.key.as_str()).collect();
            let has = if keys.is_empty() { "none".into() } else { keys.join(", ") };
            return Err(format!("the macro has no option {key}; it has {has}"));
        };
        all.insert(key.clone(), opt.take(v)?);
    }
    Ok(all)
}

/// Those of `kept` that still fit, after the macro was changed.
pub(crate) fn fitting(options: &[Opt], kept: &Values) -> Values {
    let fits = |k: &str, v: &Value| options.iter().any(|o| o.key == k && o.take(v).is_ok());
    kept.iter().filter(|(k, v)| fits(k, v)).map(|(k, v)| (k.clone(), v.clone())).collect()
}

/// What is chosen, on one line. Without `all`, what is 0 or off is left out.
pub(crate) fn line(options: &[Opt], values: &Values, all: bool) -> String {
    let one = |o: &Opt| {
        let v = values.get(&o.key).unwrap_or(&o.default);
        match v {
            Value::Bool(on) if all => Some(format!("{} {}", o.label, if *on { "on" } else { "off" })),
            Value::Bool(on) => on.then(|| o.label.clone()),
            Value::String(s) => Some(format!("{} {s}", o.label)),
            v => (all || v.as_i64() != Some(0)).then(|| format!("{} {v}", o.label)),
        }
    };
    options.iter().filter_map(one).collect::<Vec<_>>().join(" · ")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn carving() -> Vec<Opt> {
        read(&json!([
            {"key": "earth", "label": "땅", "max": 99},
            {"key": "laps", "min": 1, "max": 9, "default": 3},
            {"key": "wood", "choices": ["pine", "cedar"]},
            {"key": "careful", "default": false},
        ]))
        .unwrap()
    }

    fn map(v: Value) -> Values {
        v.as_object().unwrap().clone()
    }

    #[test]
    fn options_have_values_that_fit_them() {
        let o = carving();
        let own = defaults(&o);
        assert_eq!(Value::Object(own.clone()), json!({"earth": 0, "laps": 3, "wood": "pine", "careful": false}));
        let chosen = with(&o, &own, &map(json!({"earth": 10.0, "careful": true}))).unwrap();
        assert_eq!(Value::Object(chosen.clone()), json!({"earth": 10, "laps": 3, "wood": "pine", "careful": true}));
        assert_eq!(line(&o, &chosen, false), "땅 10 · laps 3 · wood pine · careful");
        assert_eq!(line(&o, &own, true), "땅 0 · laps 3 · wood pine · careful off");
        for (bad, says) in [
            (json!({"earth": 100}), "0 to 99"),
            (json!({"earth": 1.5}), "whole number"),
            (json!({"laps": "3"}), "1 to 9"),
            (json!({"wood": "oak"}), "pine, cedar"),
            (json!({"careful": 1}), "true or false"),
            (json!({"fire": 1}), "earth, laps, wood, careful"),
        ] {
            let e = with(&o, &own, &map(bad)).unwrap_err();
            assert!(e.contains(says), "{e}");
        }
        // what was kept for the macro before it changed
        let kept = map(json!({"earth": 7, "laps": 50, "gone": 1}));
        assert_eq!(Value::Object(fitting(&o, &kept)), json!({"earth": 7}));
        let again = read(&Value::Array(o.iter().map(Opt::to_json).collect())).unwrap();
        assert_eq!(again, o);
    }

    #[test]
    fn options_that_make_no_sense_are_refused() {
        for bad in [
            json!({"key": "a"}),
            json!([{"label": "a", "max": 3}]),
            json!([{"key": "a"}]),
            json!([{"key": "a", "max": 0}]),
            json!([{"key": "a", "max": 3, "default": 4}]),
            json!([{"key": "a", "max": 3, "defualt": 1}]),
            json!([{"key": "a", "choices": ["one"]}]),
            json!([{"key": "a", "choices": ["one", "one"]}]),
            json!([{"key": "a", "choices": ["one", "two"], "default": "three"}]),
            json!([{"key": "a\nb", "max": 3}]),
            json!([{"key": "a", "max": 3}, {"key": "a", "max": 4}]),
        ] {
            assert!(read(&bad).is_err(), "{bad}");
        }
        assert_eq!(read(&Value::Null), Ok(Vec::new()));
    }
}
