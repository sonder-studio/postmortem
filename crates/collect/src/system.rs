use serde::Serialize;

#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct System {
    pub windows: Option<String>,
    pub processor: Option<String>,
    pub board: Option<String>,
    pub bios: Option<String>,
    pub memory_gb: Option<u64>,
    pub graphics: Vec<String>,
}
