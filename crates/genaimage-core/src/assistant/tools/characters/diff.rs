//! The structured difference shown before a new spec version is written.
//!
//! The diff is a pure function of two specs, so a preview built from it is
//! deterministic. Nothing is trimmed or merged: an element is matched by its id,
//! a palette entry by its name (occurrence by occurrence when a name repeats)
//! and a view by its name. A section whose order changed says so and lists the
//! resulting order of its keys, because a reorder has no added, removed or
//! changed entry to show.

use std::collections::BTreeMap;

use serde::Serialize;
use serde_json::{json, Map, Value};

use crate::characters::{CharacterSpec, PaletteEntry, SpecElement};

pub(super) struct SpecDiff {
    pub value: Value,
    pub unchanged: bool,
    pub summary: String,
}

type Keyed<'a, T> = Vec<((String, usize), &'a T)>;

struct Section {
    added: Vec<Value>,
    removed: Vec<Value>,
    changed: Vec<Value>,
    reordered: bool,
    /// Every key in the new order, kept only when the order changed, so that a
    /// reorder, which carries no other entry, is still shown.
    order_after: Vec<String>,
}

pub(super) fn spec_diff(before: Option<&CharacterSpec>, after: &CharacterSpec) -> SpecDiff {
    let empty = CharacterSpec {
        summary: String::new(),
        elements: Vec::new(),
        palette: Vec::new(),
        views: Vec::new(),
        style_notes: None,
    };
    let first = before.is_none();
    let before = before.unwrap_or(&empty);
    let summary = (first || before.summary != after.summary).then(|| {
        json!({
            "before": (!first).then_some(&before.summary),
            "after": after.summary
        })
    });
    let style_notes = (before.style_notes != after.style_notes)
        .then(|| json!({"before": before.style_notes, "after": after.style_notes}));
    let elements = section(
        "id",
        keyed(&before.elements, |element| element.id.clone()),
        keyed(&after.elements, |element| element.id.clone()),
        |element: &SpecElement| {
            vec![
                ("category", json!(element.category)),
                ("description", json!(element.description)),
                ("requirement", json!(element.requirement)),
            ]
        },
    );
    let palette = section(
        "name",
        keyed(&before.palette, |entry| entry.name.clone()),
        keyed(&after.palette, |entry| entry.name.clone()),
        |entry: &PaletteEntry| vec![("hex", json!(entry.hex)), ("role", json!(entry.role))],
    );
    let views = section(
        "view",
        keyed(&before.views, |view| view_name(*view)),
        keyed(&after.views, |view| view_name(*view)),
        |_| Vec::new(),
    );
    let reordered = |section: &Section| if section.reordered { " reordered" } else { "" };
    let counts = format!(
        "{} summary, {} style notes; elements +{} -{} ~{}{}; palette +{} -{} ~{}{}; views +{} -{}{}",
        usize::from(summary.is_some()),
        usize::from(style_notes.is_some()),
        elements.added.len(),
        elements.removed.len(),
        elements.changed.len(),
        reordered(&elements),
        palette.added.len(),
        palette.removed.len(),
        palette.changed.len(),
        reordered(&palette),
        views.added.len(),
        views.removed.len(),
        reordered(&views),
    );
    let unchanged = summary.is_none()
        && style_notes.is_none()
        && [&elements, &palette, &views].iter().all(|section| {
            section.added.is_empty()
                && section.removed.is_empty()
                && section.changed.is_empty()
                && !section.reordered
        });
    let value = json!({
        "unchanged": unchanged,
        "summary": summary,
        "style_notes": style_notes,
        "elements": elements.into_value(),
        "palette": palette.into_value(),
        "views": views.into_view_value(),
    });
    SpecDiff {
        value,
        unchanged,
        summary: counts,
    }
}

fn view_name(view: crate::characters::View) -> String {
    serde_json::to_value(view)
        .ok()
        .and_then(|value| value.as_str().map(str::to_owned))
        .expect("a view serialises as a string")
}

fn names(values: &[Value]) -> Vec<Value> {
    values.iter().map(|value| value["view"].clone()).collect()
}

impl Section {
    fn into_value(self) -> Value {
        let mut value = json!({
            "added": self.added,
            "removed": self.removed,
            "changed": self.changed,
            "reordered": self.reordered
        });
        self.attach_order(&mut value);
        value
    }

    fn into_view_value(self) -> Value {
        let mut value = json!({
            "added": names(&self.added),
            "removed": names(&self.removed),
            "reordered": self.reordered
        });
        self.attach_order(&mut value);
        value
    }

    fn attach_order(self, value: &mut Value) {
        if self.reordered {
            value["order_after"] = json!(self.order_after);
        }
    }
}

/// Matches a repeated key occurrence by occurrence, so no entry is merged away.
fn keyed<'a, T>(items: &'a [T], key: impl Fn(&T) -> String) -> Keyed<'a, T> {
    let mut seen: BTreeMap<String, usize> = BTreeMap::new();
    items
        .iter()
        .map(|item| {
            let name = key(item);
            let occurrence = seen.entry(name.clone()).or_default();
            *occurrence += 1;
            ((name, *occurrence), item)
        })
        .collect()
}

fn section<T: Serialize>(
    label: &str,
    before: Keyed<'_, T>,
    after: Keyed<'_, T>,
    fields: impl Fn(&T) -> Vec<(&'static str, Value)>,
) -> Section {
    let before_by_key: BTreeMap<&(String, usize), &T> =
        before.iter().map(|(key, item)| (key, *item)).collect();
    let after_by_key: BTreeMap<&(String, usize), &T> =
        after.iter().map(|(key, item)| (key, *item)).collect();
    let described = |key: &(String, usize), item: &T| -> Value {
        if label == "view" {
            return json!({"view": key.0});
        }
        json!(item)
    };
    let mut section = Section {
        added: Vec::new(),
        removed: Vec::new(),
        changed: Vec::new(),
        reordered: false,
        order_after: Vec::new(),
    };
    for (key, item) in &after {
        match before_by_key.get(key) {
            None => section.added.push(described(key, item)),
            Some(old) => {
                let (old_fields, new_fields) = (fields(old), fields(item));
                let differing: Vec<_> = old_fields
                    .iter()
                    .zip(&new_fields)
                    .filter(|(old, new)| old.1 != new.1)
                    .map(|(old, _)| old.0)
                    .collect();
                if !differing.is_empty() {
                    let mut entry = Map::new();
                    entry.insert(label.to_owned(), json!(key.0));
                    if key.1 > 1 {
                        entry.insert("occurrence".into(), json!(key.1));
                    }
                    entry.insert("fields".into(), json!(differing));
                    entry.insert("before".into(), json!(old));
                    entry.insert("after".into(), json!(item));
                    section.changed.push(Value::Object(entry));
                }
            }
        }
    }
    for (key, item) in &before {
        if !after_by_key.contains_key(key) {
            section.removed.push(described(key, item));
        }
    }
    let common = |side: &Keyed<'_, T>, other: &BTreeMap<&(String, usize), &T>| {
        side.iter()
            .filter(|(key, _)| other.contains_key(key))
            .map(|(key, _)| key.clone())
            .collect::<Vec<_>>()
    };
    section.reordered = common(&before, &after_by_key) != common(&after, &before_by_key);
    if section.reordered {
        section.order_after = after.iter().map(|(key, _)| key.0.clone()).collect();
    }
    section
}
