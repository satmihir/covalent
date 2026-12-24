//! Validation and replacement of the charts and lists a coding session shows.
use super::{by_id, Chart, Item, Items, Job, JobReportError, Point, Report};
use rusqlite::{params, Connection};
use serde_json::{json, Value};

pub(super) const CHART_DESCRIPTION: &str = "Show a measured figure over attempts or compare measured alternatives. For attempts, put the starting measurement first and mark each point kept, dropped, or open. Use a stable title to replace an earlier chart as the work progresses.";
pub(super) const ITEMS_DESCRIPTION: &str = "Show a list of things being worked through, with each item's current state. Use a stable title to replace an earlier list as the work progresses.";

// Bound text by characters, not bytes, so clipping preserves valid UTF-8. Keep interior
// whitespace and plain text intact rather than interpreting it as markup.
const TEXT_LIMIT: usize = 300;

fn required_text(object: &Value, key: &str) -> Result<String, String> {
    let text = object
        .get(key)
        .and_then(Value::as_str)
        .ok_or_else(|| format!("Provide {key} as a nonempty string."))?;
    let text = text.trim();
    if text.is_empty() {
        return Err(format!("Provide {key} as a nonempty string."));
    }
    Ok(text.chars().take(TEXT_LIMIT).collect())
}

fn optional_text(object: &Value, key: &str) -> Result<Option<String>, String> {
    match object.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(text)) => {
            let text = text.trim();
            Ok((!text.is_empty()).then(|| text.chars().take(TEXT_LIMIT).collect()))
        }
        Some(_) => Err(format!("Provide {key} as a string, or leave it out.")),
    }
}

fn number(value: &Value, name: &str) -> Result<f64, String> {
    value
        .as_f64()
        .filter(|n| n.is_finite())
        .ok_or_else(|| format!("Provide {name} as a finite number."))
}

fn optional_number(object: &Value, key: &str) -> Result<Option<f64>, String> {
    match object.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(value) => number(value, key).map(Some),
    }
}

pub(super) fn chart(args: &Value) -> Result<Chart, String> {
    if !args.is_object() {
        return Err("Provide chart arguments as an object.".into());
    }
    let title = required_text(args, "title")?;
    let kind = args
        .get("kind")
        .and_then(Value::as_str)
        .ok_or("Provide kind as attempts or compare.")?;
    if !matches!(kind, "attempts" | "compare") {
        return Err("Set kind to attempts or compare.".into());
    }
    let points = args
        .get("points")
        .and_then(Value::as_array)
        .ok_or("Provide points as an array of 1 to 40 points.")?;
    if !(1..=40).contains(&points.len()) {
        return Err("Provide 1 to 40 points.".into());
    }
    let mut parsed = Vec::with_capacity(points.len());
    for (index, point) in points.iter().enumerate() {
        if !point.is_object() {
            return Err(format!(
                "Point {} must be an object with a label and value.",
                index + 1
            ));
        }
        let label =
            required_text(point, "label").map_err(|e| format!("Point {}: {e}", index + 1))?;
        let value = number(point.get("value").unwrap_or(&Value::Null), "value")
            .map_err(|e| format!("Point {}: {e}", index + 1))?;
        let outcome = match point.get("outcome") {
            None | Some(Value::Null) => None,
            Some(Value::String(value)) if value.trim().is_empty() => None,
            Some(Value::String(value)) => Some(value.clone()),
            Some(_) => {
                return Err(format!(
                    "Point {}: set outcome to kept, dropped, or open.",
                    index + 1
                ))
            }
        };
        if outcome
            .as_deref()
            .is_some_and(|s| !matches!(s, "kept" | "dropped" | "open"))
            || (kind == "attempts" && outcome.is_none())
        {
            return Err(format!(
                "Point {}: set outcome to kept, dropped, or open{}.",
                index + 1,
                if kind == "compare" {
                    ", or leave it out"
                } else {
                    ""
                }
            ));
        }
        let note = optional_text(point, "note").map_err(|e| format!("Point {}: {e}", index + 1))?;
        parsed.push(Point {
            label,
            value,
            outcome,
            note,
        });
    }
    Ok(Chart {
        title,
        kind: kind.into(),
        unit: optional_text(args, "unit")?,
        goal: optional_number(args, "goal")?,
        points: parsed,
    })
}

pub(super) fn items(args: &Value) -> Result<Items, String> {
    if !args.is_object() {
        return Err("Provide list arguments as an object.".into());
    }
    let title = required_text(args, "title")?;
    let rows = args
        .get("rows")
        .and_then(Value::as_array)
        .ok_or("Provide rows as an array of up to 60 items.")?;
    if rows.len() > 60 {
        return Err("Provide at most 60 rows.".into());
    }
    let mut parsed = Vec::with_capacity(rows.len());
    for (index, row) in rows.iter().enumerate() {
        if !row.is_object() {
            return Err(format!(
                "Row {} must be an object with text and state.",
                index + 1
            ));
        }
        let text = required_text(row, "text").map_err(|e| format!("Row {}: {e}", index + 1))?;
        let state = row.get("state").and_then(Value::as_str).ok_or_else(|| {
            format!(
                "Row {}: set state to todo, doing, done, or stuck.",
                index + 1
            )
        })?;
        if !matches!(state, "todo" | "doing" | "done" | "stuck") {
            return Err(format!(
                "Row {}: set state to todo, doing, done, or stuck.",
                index + 1
            ));
        }
        let detail = optional_text(row, "detail").map_err(|e| format!("Row {}: {e}", index + 1))?;
        parsed.push(Item {
            text,
            state: state.into(),
            detail,
        });
    }
    Ok(Items {
        title,
        rows: parsed,
    })
}

pub(super) fn put_chart(charts: &mut Vec<Chart>, new: Chart) -> Result<(), String> {
    if let Some(old) = charts.iter_mut().find(|chart| chart.title == new.title) {
        *old = new;
    } else if charts.len() < 4 {
        charts.push(new);
    } else {
        return Err("A job can show at most 4 charts; replace an existing title instead.".into());
    }
    Ok(())
}

pub(super) fn put_items(lists: &mut Vec<Items>, new: Items) -> Result<(), String> {
    if let Some(old) = lists.iter_mut().find(|list| list.title == new.title) {
        *old = new;
    } else if lists.len() < 4 {
        lists.push(new);
    } else {
        return Err("A job can show at most 4 lists; replace an existing title instead.".into());
    }
    Ok(())
}

/// Replace reports on all working jobs for the seat atomically: if any job is at
/// the title limit, no job is changed and the caller can repair the tool call.
pub(super) fn save(
    conn: &Connection,
    seat: &str,
    report: &Report,
) -> Result<Vec<Job>, JobReportError> {
    let tx = conn.unchecked_transaction()?;
    let ids: Vec<String> = {
        let mut statement =
            tx.prepare("SELECT id FROM jobs WHERE seat = ?1 AND state = 'working' ORDER BY rowid")?;
        let rows = statement.query_map([seat], |row| row.get(0))?;
        rows.collect::<rusqlite::Result<_>>()?
    };
    let mut changes = Vec::new();
    for id in ids {
        let mut job = by_id(&tx, &id)?.ok_or(rusqlite::Error::QueryReturnedNoRows)?;
        let (column, value) = match report {
            Report::Chart(chart) => {
                let old = job.charts.clone();
                put_chart(&mut job.charts, chart.clone()).map_err(JobReportError::Refused)?;
                if old == job.charts {
                    continue;
                }
                (
                    "charts",
                    serde_json::to_string(&job.charts).expect("charts are serializable"),
                )
            }
            Report::Items(items) => {
                let old = job.items.clone();
                put_items(&mut job.items, items.clone()).map_err(JobReportError::Refused)?;
                if old == job.items {
                    continue;
                }
                (
                    "items",
                    serde_json::to_string(&job.items).expect("lists are serializable"),
                )
            }
            _ => unreachable!("only charts and lists are saved here"),
        };
        changes.push((id, column, value));
    }
    let mut jobs = Vec::with_capacity(changes.len());
    for (id, column, value) in changes {
        let sql = match column {
            "charts" => "UPDATE jobs SET charts = ?2 WHERE id = ?1",
            _ => "UPDATE jobs SET items = ?2 WHERE id = ?1",
        };
        tx.execute(sql, params![id, value])?;
        jobs.push(by_id(&tx, &id)?.ok_or(rusqlite::Error::QueryReturnedNoRows)?);
    }
    tx.commit()?;
    Ok(jobs)
}

pub(super) fn chart_schema() -> Value {
    json!({
        "type": "object",
        "properties": {
            "title": {"type": "string", "minLength": 1, "description": "A stable title; reuse it to replace the chart."},
            "kind": {"type": "string", "enum": ["attempts", "compare"], "description": "Attempts require an outcome on every point; compare shows alternatives."},
            "unit": {"type": "string"},
            "goal": {"type": "number"},
            "points": {"type": "array", "minItems": 1, "maxItems": 40,
                "items": {"type": "object", "properties": {
                    "label": {"type": "string", "minLength": 1},
                    "value": {"type": "number"},
                    "outcome": {"type": "string", "enum": ["kept", "dropped", "open"], "description": "Required on each point for attempts; optional for compare."},
                    "note": {"type": "string"}
                }, "required": ["label", "value"]}}
        },
        "required": ["title", "kind", "points"]
    })
}

pub(super) fn items_schema() -> Value {
    json!({
        "type": "object",
        "properties": {
            "title": {"type": "string", "minLength": 1, "description": "A stable title; reuse it to replace the list."},
            "rows": {"type": "array", "maxItems": 60, "items": {
                "type": "object", "properties": {
                    "text": {"type": "string", "minLength": 1},
                    "state": {"type": "string", "enum": ["todo", "doing", "done", "stuck"]},
                    "detail": {"type": "string"}
                }, "required": ["text", "state"]
            }}
        },
        "required": ["title", "rows"]
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn attempt() -> Value {
        json!({"title":"Speed", "kind":"attempts", "unit":"ms", "goal": 2.5,
            "points":[{"label":"Start", "value": 5, "outcome":"kept"},
                      {"label":"Next", "value": 3.5, "outcome":"open", "note":"trying"}]})
    }

    #[test]
    fn chart_validates_and_preserves_optional_values() {
        let result = chart(&attempt()).unwrap();
        assert_eq!(result.title, "Speed");
        assert_eq!(result.unit.as_deref(), Some("ms"));
        assert_eq!(result.goal, Some(2.5));
        assert_eq!(result.points[0].outcome.as_deref(), Some("kept"));
        assert_eq!(result.points[1].note.as_deref(), Some("trying"));
        let compare = chart(
            &json!({"title":"Compare", "kind":"compare", "unit":"  ", "goal":null,
            "points":[{"label":"A", "value":-4, "outcome":" ", "note":""}]}),
        )
        .unwrap();
        assert_eq!(compare.unit, None);
        assert_eq!(compare.goal, None);
        assert_eq!(compare.points[0].outcome, None);
        assert_eq!(compare.points[0].note, None);
    }

    #[test]
    fn invalid_charts_explain_how_to_repair() {
        for (path, value, expected) in [
            ("title", json!("   "), "title"),
            ("title", json!(1), "title"),
            ("kind", json!("other"), "attempts"),
            ("points", json!([]), "1 to 40"),
            ("points", json!(null), "points"),
            ("goal", json!("fast"), "finite number"),
            ("unit", json!({}), "unit"),
        ] {
            let mut value_to_test = attempt();
            value_to_test[path] = value;
            assert!(chart(&value_to_test).unwrap_err().contains(expected));
        }
        for (field, value, expected) in [
            ("label", json!(""), "label"),
            ("value", json!(null), "value"),
            ("outcome", json!("maybe"), "kept"),
            ("outcome", json!(null), "kept"),
            ("note", json!(2), "note"),
        ] {
            let mut value_to_test = attempt();
            value_to_test["points"][0][field] = value;
            assert!(chart(&value_to_test).unwrap_err().contains(expected));
        }
        let mut missing = attempt();
        missing["points"][0]
            .as_object_mut()
            .unwrap()
            .remove("outcome");
        assert!(chart(&missing).unwrap_err().contains("outcome"));
        assert!(chart(&json!({"title":"x","kind":"compare","points":[false]})).is_err());
        assert!(chart(&json!([])).is_err());
        let point = json!({"label":"x","value":1,"outcome":"dropped"});
        assert!(
            chart(&json!({"title":"x","kind":"attempts","points":vec![point.clone();40]})).is_ok()
        );
        assert!(chart(&json!({"title":"x","kind":"attempts","points":vec![point;41]})).is_err());
    }

    #[test]
    fn lists_validate_rows_and_bound_unicode_text() {
        let long = "é".repeat(TEXT_LIMIT + 20);
        let list = items(&json!({"title":long, "rows":[
            {"text":"first", "state":"todo"}, {"text":"second", "state":"doing", "detail":" "},
            {"text":"third", "state":"done", "detail":"proof"}, {"text":"fourth", "state":"stuck"}
        ]}))
        .unwrap();
        assert_eq!(list.title.chars().count(), TEXT_LIMIT);
        assert_eq!(list.rows[0].detail, None);
        assert_eq!(list.rows[1].detail, None);
        assert_eq!(list.rows[2].detail.as_deref(), Some("proof"));
        assert!(items(&json!({"title":"empty", "rows":[]})).is_ok());
        let row = json!({"text":"ok", "state":"done"});
        assert!(items(&json!({"title":"x", "rows":vec![row.clone();60]})).is_ok());
        assert!(items(&json!({"title":"x", "rows":vec![row;61]}))
            .unwrap_err()
            .contains("60"));
        for row in [
            json!({"text":"", "state":"done"}),
            json!({"text":"x", "state":"bad"}),
            json!({"text":"x", "state":"done", "detail":false}),
            json!("not an object"),
        ] {
            assert!(items(&json!({"title":"x", "rows":[row]})).is_err());
        }
        assert!(items(&json!({"title":"  ", "rows":[]})).is_err());
        assert!(items(&json!({"title":"x", "rows":{}})).is_err());
    }

    #[test]
    fn replacements_keep_first_order_and_limits_do_not_mutate() {
        let make_chart = |title: &str, value| {
            chart(&json!({"title":title,"kind":"compare", "points":[{"label":"a","value":value}]}))
                .unwrap()
        };
        let mut charts = Vec::new();
        for title in ["one", "two", "three", "four"] {
            put_chart(&mut charts, make_chart(title, 1)).unwrap();
        }
        put_chart(&mut charts, make_chart("two", 9)).unwrap();
        assert_eq!(
            charts.iter().map(|c| c.title.as_str()).collect::<Vec<_>>(),
            vec!["one", "two", "three", "four"]
        );
        assert_eq!(charts[1].points[0].value, 9.0);
        let before = charts.clone();
        assert!(put_chart(&mut charts, make_chart("five", 1)).is_err());
        assert_eq!(charts, before);
        let make_list = |title: &str, text: &str| {
            items(&json!({"title":title, "rows":[{"text":text,"state":"todo"}]})).unwrap()
        };
        let mut lists = Vec::new();
        for title in ["one", "two", "three", "four"] {
            put_items(&mut lists, make_list(title, "old")).unwrap();
        }
        put_items(&mut lists, make_list("two", "new")).unwrap();
        assert_eq!(lists[1].rows[0].text, "new");
        let before = lists.clone();
        assert!(put_items(&mut lists, make_list("five", "new")).is_err());
        assert_eq!(lists, before);
    }

    #[test]
    fn schemas_describe_nested_arguments_and_limits() {
        let chart = chart_schema();
        assert_eq!(chart["properties"]["points"]["minItems"], 1);
        assert_eq!(chart["properties"]["points"]["maxItems"], 40);
        assert_eq!(
            chart["properties"]["kind"]["enum"],
            json!(["attempts", "compare"])
        );
        assert_eq!(
            chart["properties"]["points"]["items"]["required"],
            json!(["label", "value"])
        );
        assert_eq!(
            chart["properties"]["points"]["items"]["properties"]["outcome"]["enum"],
            json!(["kept", "dropped", "open"])
        );
        fn assert_plain(schema: &Value) {
            match schema {
                Value::Object(object) => {
                    for (key, value) in object {
                        if key == "type" {
                            assert!(value.is_string(), "host tool schemas require a single type");
                        }
                        assert!(!matches!(
                            key.as_str(),
                            "allOf" | "anyOf" | "oneOf" | "if" | "then" | "else"
                        ));
                        assert_plain(value);
                    }
                }
                Value::Array(values) => values.iter().for_each(assert_plain),
                _ => {}
            }
        }
        assert_plain(&chart);
        let list = items_schema();
        assert_plain(&list);
        assert_eq!(list["properties"]["rows"]["maxItems"], 60);
        assert_eq!(
            list["properties"]["rows"]["items"]["properties"]["state"]["enum"],
            json!(["todo", "doing", "done", "stuck"])
        );
        assert_eq!(
            list["properties"]["rows"]["items"]["required"],
            json!(["text", "state"])
        );
    }
}
