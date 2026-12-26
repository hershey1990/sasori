//! Core records to domain terminals, through the types generated from the schema.

use crate::schema;
use sasori_domain::{AgentState, AgentStatus, Terminal, TerminalId};
use serde_json::{Value, json};

/// None (and a warning) for a record this schema can't read.
pub(crate) fn terminal(record: &Value) -> Option<Terminal> {
    let mut record = record.clone();
    drop_nulls(&mut record);
    // Cores before the status object sent the bare word.
    if let Some(word) = record["status"].as_str() {
        record["status"] = json!({ "state": word });
    }
    let t: schema::Terminal = match serde_json::from_value(record) {
        Ok(t) => t,
        Err(e) => {
            tracing::warn!("ignoring a terminal record the schema can't read: {e}");
            return None;
        }
    };
    let program = t
        .foreground
        .as_ref()
        .map(|f| f.name.clone())
        .filter(|name| !name.is_empty())
        .or_else(|| t.argv.first().map(|a| program_name(a)))
        .unwrap_or_default();
    Some(Terminal {
        id: TerminalId::new(t.address),
        name: t.name,
        title: t.title,
        program,
        cwd: t.foreground.map(|f| f.cwd).filter(|cwd| !cwd.is_empty()).unwrap_or(t.cwd),
        status: t.status.map(|s| AgentStatus { state: AgentState::from_word(&s.state), app: s.app, message: s.msg }),
        parent: t.parent.filter(|p| !p.is_empty()).map(TerminalId::new),
        activity_ms: t.status_ms.filter(|&ms| ms > 0).or(Some(t.created_ms).filter(|&ms| ms > 0)),
    })
}

/// A core may send null where the schema only allows leaving a field out.
fn drop_nulls(value: &mut Value) {
    if let Value::Object(map) = value {
        map.retain(|_, v| !v.is_null());
        map.values_mut().for_each(drop_nulls);
    }
}

/// `C:\Windows\System32\cmd.exe` and `/usr/bin/zsh` name `cmd` and `zsh`.
fn program_name(path: &str) -> String {
    let file = path.rsplit(['/', '\\']).next().unwrap_or(path);
    file.strip_suffix(".exe").or_else(|| file.strip_suffix(".EXE")).unwrap_or(file).to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn record() -> Value {
        json!({
            "address": "vps/t3", "labels": {}, "argv": ["C:\\Windows\\System32\\cmd.exe"], "cwd": "C:\\src",
            "state": "live", "created_ms": 1, "screen": "exact", "cols": 80, "rows": 24,
        })
    }

    #[test]
    fn unknown_fields_and_new_status_words_are_kept_readable() {
        let mut r = record();
        r["invented_by_a_newer_core"] = json!({"x": 1});
        r["title"] = Value::Null;
        r["status"] = json!({"state": "pondering", "app": null, "extra": true});
        let t = terminal(&r).unwrap();
        assert_eq!((t.id.as_str(), t.program.as_str()), ("vps/t3", "cmd"));
        assert_eq!(t.status.unwrap().state, AgentState::Other("pondering".into()));
    }

    #[test]
    fn the_foreground_program_and_folder_win() {
        let mut r = record();
        r["foreground"] = json!({"name": "vim", "argv": ["vim"], "cwd": "/home/a/app", "pid": 7});
        r["status"] = json!("working");
        let t = terminal(&r).unwrap();
        assert_eq!((t.program.as_str(), t.cwd.as_str()), ("vim", "/home/a/app"));
        assert_eq!(t.status.unwrap().state, AgentState::Working);
    }

    #[test]
    fn a_record_without_an_address_is_skipped() {
        let mut r = record();
        r.as_object_mut().unwrap().remove("address");
        assert!(terminal(&r).is_none());
    }

    #[test]
    fn activity_uses_status_time_else_creation() {
        let mut r = record();
        assert_eq!(terminal(&r).unwrap().activity_ms, Some(1));
        r["status"] = json!({"state": "working", "status_ms": 250});
        r["status_ms"] = json!(250);
        assert_eq!(terminal(&r).unwrap().activity_ms, Some(250));
    }

    #[test]
    fn a_parent_address_is_kept_for_subagent_grouping() {
        let mut r = record();
        assert!(terminal(&r).unwrap().parent.is_none());
        r["parent"] = json!("t1");
        assert_eq!(terminal(&r).unwrap().parent.map(|p| p.as_str().to_owned()), Some("t1".to_owned()));
        r["parent"] = Value::Null;
        assert!(terminal(&r).unwrap().parent.is_none());
    }
}
