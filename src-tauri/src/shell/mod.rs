pub mod cli;
pub mod operations;

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum ContextAction {
    OpenRepo,
    Update,
    Commit,
    Push,
    Add,
    Log,
    CloneRepo,
    LocalCopyRepo,
    InitialiseRepo,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum WindowRouting {
    NewWindow,
    ReuseWindow,
}
