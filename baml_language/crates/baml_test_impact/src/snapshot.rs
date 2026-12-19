use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Fingerprint(pub u128);

impl std::fmt::Display for Fingerprint {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{:032x}", self.0)
    }
}

impl Serialize for Fingerprint {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.to_string())
    }
}

impl<'de> Deserialize<'de> for Fingerprint {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let text = String::deserialize(deserializer)?;
        u128::from_str_radix(&text, 16)
            .map(Fingerprint)
            .map_err(serde::de::Error::custom)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ImpactSnapshot {
    pub toolchain: String,
    pub init_order: Fingerprint,
    #[serde(default)]
    pub sources: Fingerprint,
    pub roots: Vec<RootSnapshot>,
    pub incomplete: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RootSnapshot {
    pub key: String,
    pub kind: RootKind,
    pub display: String,
    pub fingerprint: Fingerprint,
    pub reads_mutable: Vec<String>,
    #[serde(default)]
    pub writes_mutable: Vec<String>,
    #[serde(default)]
    pub effects: Vec<String>,
}

pub const UNKNOWN_EFFECTS: &str = "$unknown";

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Io {
    pub reads_external: bool,
    pub writes_external: bool,
    pub reads_environment: bool,
}

impl RootSnapshot {
    pub fn io(&self, ignored: &std::collections::BTreeSet<String>) -> Io {
        io_of_effects(
            self.effects
                .iter()
                .map(String::as_str)
                .filter(|effect| !ignored.contains(*effect)),
        )
    }
}

pub fn io_of_effects<'a>(effects: impl IntoIterator<Item = &'a str>) -> Io {
    let mut io = Io::default();
    for effect in effects {
        match effect {
            "FsRead" => io.reads_external = true,
            "FsWrite" | "Lock" => io.writes_external = true,
            "Net" | "Process" => {
                io.writes_external = true;
                io.reads_environment = true;
            }
            "Env" | "Clock" | "Random" => io.reads_environment = true,
            UNKNOWN_EFFECTS => {
                io.reads_external = true;
                io.writes_external = true;
                io.reads_environment = true;
            }
            _ => {}
        }
    }
    io
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum RootKind {
    Test { site: String },
    Initializer,
}
