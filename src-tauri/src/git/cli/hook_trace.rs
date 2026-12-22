use std::collections::{HashMap, HashSet};
use std::fs::File;
use std::io::Read;
use std::path::Path;
use std::sync::Arc;

use super::{CommitProgressEvent, GitResult};

pub(super) struct HookTrace {
    file: File,
    pending: Vec<u8>,
    root: Option<String>,
    hooks: Vec<(String, String)>,
    exits: HashMap<String, i32>,
    announced: HashSet<String>,
    finished: HashSet<String>,
}

impl HookTrace {
    pub(super) fn new(path: &Path) -> GitResult<Self> {
        Ok(Self {
            file: File::open(path)?,
            pending: Vec::new(),
            root: None,
            hooks: Vec::new(),
            exits: HashMap::new(),
            announced: HashSet::new(),
            finished: HashSet::new(),
        })
    }

    pub(super) fn read_available(
        &mut self,
        progress: &Arc<dyn Fn(CommitProgressEvent) + Send + Sync>,
    ) -> GitResult<()> {
        self.file.read_to_end(&mut self.pending)?;
        let complete = self
            .pending
            .iter()
            .rposition(|byte| *byte == b'\n')
            .map_or(0, |position| position + 1);
        let records: Vec<u8> = self.pending.drain(..complete).collect();
        for line in records.split(|byte| *byte == b'\n') {
            let Ok(event) = serde_json::from_slice::<serde_json::Value>(line) else {
                continue;
            };
            let Some(session) = event.get("sid").and_then(|value| value.as_str()) else {
                continue;
            };
            let root = self.root.get_or_insert_with(|| session.to_owned());
            if session != root
                && !session
                    .strip_prefix(root.as_str())
                    .is_some_and(|suffix| suffix.starts_with('/'))
            {
                continue;
            }
            let Some(child) = event.get("child_id").and_then(|value| value.as_u64()) else {
                continue;
            };
            let key = format!("{session}:{child}");
            match event.get("event").and_then(|value| value.as_str()) {
                Some("child_start")
                    if event.get("child_class").and_then(|value| value.as_str())
                        == Some("hook") =>
                {
                    if let Some(name) = event.get("hook_name").and_then(|value| value.as_str()) {
                        self.hooks.push((key.clone(), name.to_owned()));
                        if self.announced.insert(key.clone()) {
                            progress(CommitProgressEvent::HookStarted {
                                hook_name: name.to_owned(),
                            });
                        }
                        if let Some(code) = self.exits.get(&key)
                            && self.finished.insert(key)
                        {
                            progress(CommitProgressEvent::HookFinished {
                                hook_name: name.to_owned(),
                                exit_status: Some(*code),
                            });
                        }
                    }
                }
                Some("child_exit") => {
                    if let Some(code) = event.get("code").and_then(|value| value.as_i64()) {
                        self.exits.insert(key.clone(), code as i32);
                        if let Some((_, name)) =
                            self.hooks.iter().find(|(hook_key, _)| hook_key == &key)
                            && self.finished.insert(key)
                        {
                            progress(CommitProgressEvent::HookFinished {
                                hook_name: name.clone(),
                                exit_status: Some(code as i32),
                            });
                        }
                    }
                }
                _ => {}
            }
        }
        Ok(())
    }

    pub(super) fn hooks(&self) -> Vec<(String, String, Option<i32>)> {
        self.hooks
            .iter()
            .map(|(key, name)| (key.clone(), name.clone(), self.exits.get(key).copied()))
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use std::sync::Mutex;

    #[test]
    fn reads_split_records_and_nested_sessions_once() {
        let mut file = tempfile::NamedTempFile::new().unwrap();
        let mut trace = HookTrace::new(file.path()).unwrap();
        let events = Arc::new(Mutex::new(Vec::new()));
        let recorded = Arc::clone(&events);
        let progress: Arc<dyn Fn(CommitProgressEvent) + Send + Sync> =
            Arc::new(move |event| recorded.lock().unwrap().push(event));
        write!(file, "{{\"sid\":\"root\",\"event\":\"start\"}}\n{{\"sid\":\"root/child\",\"event\":\"child_start\"").unwrap();
        trace.read_available(&progress).unwrap();
        assert!(events.lock().unwrap().is_empty());
        write!(file, ",\"child_id\":2,\"child_class\":\"hook\",\"hook_name\":\"pre-commit\"}}\n{{\"sid\":\"root/child\",\"event\":\"child_exit\",\"child_id\":2,\"code\":1}}\n").unwrap();
        trace.read_available(&progress).unwrap();
        trace.read_available(&progress).unwrap();
        assert_eq!(trace.hooks()[0].2, Some(1));
        assert_eq!(events.lock().unwrap().len(), 2);
    }
    #[test]
    fn emits_nested_hook_events_in_trace_order() {
        let mut file = tempfile::NamedTempFile::new().unwrap();
        let mut trace = HookTrace::new(file.path()).unwrap();
        let events = Arc::new(Mutex::new(Vec::new()));
        let recorded = Arc::clone(&events);
        let progress: Arc<dyn Fn(CommitProgressEvent) + Send + Sync> =
            Arc::new(move |event| recorded.lock().unwrap().push(event));
        for line in [
            r#"{"sid":"root","event":"start"}"#,
            r#"{"sid":"root","event":"child_start","child_id":1,"child_class":"hook","hook_name":"outer"}"#,
            r#"{"sid":"root/child","event":"child_start","child_id":2,"child_class":"hook","hook_name":"inner"}"#,
            r#"{"sid":"root/child","event":"child_exit","child_id":2,"code":0}"#,
            r#"{"sid":"root","event":"child_exit","child_id":1,"code":1}"#,
        ] {
            writeln!(file, "{line}").unwrap();
        }
        trace.read_available(&progress).unwrap();
        let events = events.lock().unwrap();
        assert!(
            matches!(&events[0], CommitProgressEvent::HookStarted {hook_name} if hook_name == "outer")
        );
        assert!(
            matches!(&events[1], CommitProgressEvent::HookStarted {hook_name} if hook_name == "inner")
        );
        assert!(
            matches!(&events[2], CommitProgressEvent::HookFinished {hook_name, exit_status: Some(0)} if hook_name == "inner")
        );
        assert!(
            matches!(&events[3], CommitProgressEvent::HookFinished {hook_name, exit_status: Some(1)} if hook_name == "outer")
        );
    }
}
