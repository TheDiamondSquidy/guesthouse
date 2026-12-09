// SPDX-License-Identifier: GPL-2.0-or-later
//! Presentation pacing, machine/share status models, wording lookups, and status strings.

#[cfg(test)]
use serde::Deserialize;
#[cfg(test)]
use std::collections::HashMap;
#[cfg(test)]
use std::path::Path;
#[cfg(test)]
use std::sync::OnceLock;

#[cfg(test)]
#[derive(Debug, Clone, Copy)]
pub struct PresenterPace {
    pub interval: f64,
    pub last: f64,
    pub owed: bool,
}

#[cfg(test)]
impl PresenterPace {
    pub const SLACK: f64 = 0.01;

    pub fn new(interval: f64) -> Self {
        Self { interval, last: f64::NEG_INFINITY, owed: false }
    }

    fn is_up(self, now: f64) -> bool {
        now - self.last >= self.interval - Self::SLACK
    }

    pub fn offered(&mut self, now: f64) -> bool {
        if !self.is_up(now) {
            self.owed = true;
            return false;
        }
        self.last = now;
        self.owed = false;
        true
    }

    pub fn due(&mut self, now: f64) -> bool {
        if !self.owed || !self.is_up(now) {
            return false;
        }
        self.last = now;
        self.owed = false;
        true
    }

    pub fn given(&mut self, now: f64) {
        self.last = now;
        self.owed = false;
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct MachineStatus {
    pub state: String,
    pub reason: Option<String>,
}

impl MachineStatus {
    pub fn off() -> Self {
        Self { state: "off".into(), reason: None }
    }

    pub fn is_alive(&self) -> bool {
        matches!(self.state.as_str(), "starting" | "installing" | "running" | "stopping" | "stopping_stalled")
    }

    pub fn title(&self) -> &'static str {
        match self.state.as_str() {
            "starting" => "Starting",
            "running" => "Running",
            "stopping" => "Stopping",
            "stopping_stalled" => "Still stopping",
            "failed" => "Failed",
            _ => "Off",
        }
    }

    pub fn sentence(&self, name: &str) -> String {
        match self.state.as_str() {
            "starting" => format!("{name} is starting. This takes a few seconds."),
            "running" => format!("{name} is running."),
            "stopping_stalled" => format!(
                "{name} is taking a long time to shut down. You can shut it down from inside the system, for example from the Start menu, or Force Off ends it at once and anything not saved in it is lost."
            ),
            "stopping" => format!("{name} is shutting down. Windows is closing its programs."),
            "failed" => match self.reason.as_deref().filter(|r| !r.is_empty()) {
                Some(reason) => format!("{name} stopped because something went wrong: {reason}"),
                None => format!("{name} stopped because something went wrong."),
            },
            _ => format!("{name} is turned off."),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EmptyAction {
    Start,
    ReportProblem,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EmptyScreen {
    pub message: String,
    pub action: Option<EmptyAction>,
}

pub const PICTURE_DELAY_SECS: u64 = 5;

pub fn empty_screen(
    name: &str,
    status: &MachineStatus,
    refused_reason: Option<&str>,
    seconds_without_picture: u64,
) -> EmptyScreen {
    if let Some(reason) = refused_reason {
        return EmptyScreen { message: reason.to_string(), action: None };
    }
    match status.state.as_str() {
        "off" | "failed" => EmptyScreen { message: status.sentence(name), action: Some(EmptyAction::Start) },
        "starting" | "stopping" | "stopping_stalled" => {
            EmptyScreen { message: status.sentence(name), action: None }
        }
        "running" if seconds_without_picture >= PICTURE_DELAY_SECS => EmptyScreen {
            message: format!("The picture from {name} is not coming."),
            action: Some(EmptyAction::ReportProblem),
        },
        _ => EmptyScreen { message: "No picture yet".into(), action: None },
    }
}

pub fn subtitle(state: &str, size: Option<(i32, i32)>, size_not_taken: bool) -> String {
    let mut text = state.to_string();
    if let Some((w, h)) = size {
        text.push_str(&format!(" · {w} × {h}"));
    }
    if size_not_taken {
        text.push_str(" · Screen size not taken");
    }
    text
}

pub fn system_name(kind: &str) -> &str {
    if kind == "windows" { "Windows" } else { kind }
}

pub fn drop_summary(sent: &[String], bytes: u64) -> String {
    let size = format_bytes(bytes);
    if sent.len() == 1 {
        format!("Sent {} ({size}) to the guest Desktop.", sent[0])
    } else {
        format!("Sent {} files ({size}) to the guest Desktop.", sent.len())
    }
}

fn format_bytes(bytes: u64) -> String {
    const KB: u64 = 1000;
    const MB: u64 = 1_000_000;
    const GB: u64 = 1_000_000_000;
    if bytes >= GB {
        format!("{:.1} GB", bytes as f64 / GB as f64)
    } else if bytes >= MB {
        format!("{:.1} MB", bytes as f64 / MB as f64)
    } else if bytes >= KB {
        format!("{} KB", (bytes as f64 / KB as f64).round() as u64)
    } else {
        format!("{bytes} bytes")
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ShareStatus {
    pub state: String,
    pub viewer: Option<String>,
}

#[cfg(test)]
#[derive(Deserialize)]
struct WordingEntry {
    en: String,
}

#[cfg(test)]
#[derive(Deserialize)]
struct WordingFile {
    keys: HashMap<String, WordingEntry>,
}

#[cfg(test)]
static WORDING: OnceLock<HashMap<String, String>> = OnceLock::new();

#[cfg(test)]
pub fn load_wording_from(path: Option<&Path>) -> &'static HashMap<String, String> {
    WORDING.get_or_init(|| {
        let mut candidates = Vec::new();
        if let Some(p) = path {
            candidates.push(p.to_path_buf());
        }
        candidates.push(Path::new(env!("CARGO_MANIFEST_DIR")).join("../../shared/remote-view/wording.json"));
        candidates.push(Path::new(env!("CARGO_MANIFEST_DIR")).join("../build/wording.json"));
        for candidate in candidates {
            if let Ok(bytes) = std::fs::read(&candidate)
                && let Ok(file) = serde_json::from_slice::<WordingFile>(&bytes)
            {
                return file.keys.into_iter().map(|(k, v)| (k, v.en)).collect();
            }
        }
        HashMap::new()
    })
}

#[cfg(test)]
pub fn fill_wording(text: &str, values: &[(&str, &str)]) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(open) = rest.find('{') {
        out.push_str(&rest[..open]);
        let after = &rest[open + 1..];
        if let Some(close) = after.find('}') {
            let name = &after[..close];
            if let Some((_, val)) = values.iter().find(|(k, _)| *k == name) {
                out.push_str(val);
                rest = &after[close + 1..];
                continue;
            }
        }
        out.push('{');
        rest = after;
    }
    out.push_str(rest);
    out
}

#[cfg(test)]
pub fn wording_text(key: &str, values: &[(&str, &str)], bundle_path: Option<&Path>) -> String {
    let table = load_wording_from(bundle_path);
    table.get(key).map_or_else(|| key.to_string(), |s| fill_wording(s, values))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn presenter_pace_handles_first_owed_and_zero_interval() {
        let mut pace = PresenterPace::new(0.2);
        assert!(pace.offered(1000.0));
        assert!(!pace.owed);

        assert!(!pace.offered(1000.05));
        assert!(pace.owed);
        assert!(!pace.due(1000.1));
        assert!(pace.due(1000.2));
        assert!(!pace.due(1000.5));
        assert!(!pace.owed);

        let mut fast = PresenterPace::new(0.0);
        assert!(fast.offered(100.0));
        assert!(fast.offered(100.0));
        assert!(!fast.owed);
    }

    #[test]
    fn presenter_pace_slack_and_external_given() {
        let mut pace = PresenterPace::new(0.2);
        assert!(pace.offered(100.0));
        assert!(pace.offered(100.1995));

        let mut p2 = PresenterPace::new(0.2);
        assert!(p2.offered(100.0));
        assert!(!p2.offered(100.05));
        assert!(p2.owed);
        p2.given(100.06);
        assert!(!p2.owed);
        assert!(!p2.due(101.0));
    }

    #[test]
    fn drop_summary_and_wording_work() {
        let one = drop_summary(&["notes.txt".into()], 2048);
        assert!(one.contains("notes.txt") && one.contains("guest Desktop"));
        let many = drop_summary(&["a.txt".into(), "b.txt".into()], 1_048_576);
        assert!(many.contains("2 files"));

        let table = load_wording_from(None);
        assert!(table.len() >= 20);
        assert_eq!(fill_wording("{name} wants to pair", &[("name", "{name}")]), "{name} wants to pair");
        assert_eq!(fill_wording("Remove {name}?", &[("name", "Pat's iPad")]), "Remove Pat's iPad?");
        assert_eq!(wording_text("remote_view.no_such_sentence", &[], None), "remote_view.no_such_sentence");
    }
}
