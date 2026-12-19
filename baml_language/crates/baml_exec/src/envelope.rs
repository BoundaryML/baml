use bex_vm_types::types::Program;

pub const PACK_SECTION_NAME: &str = "baaaaaaaaaaaaaml";

#[derive(Clone, Debug, borsh::BorshSerialize, borsh::BorshDeserialize)]
pub struct TargetEntry {
    pub qualified_name: String,

    pub display_name: String,

    pub subcommand_name: String,
}

#[derive(Clone, Debug, borsh::BorshSerialize, borsh::BorshDeserialize)]
pub enum PackMode {
    Single,
    Subcommand,
}

#[derive(Clone, Debug, borsh::BorshSerialize, borsh::BorshDeserialize)]
pub struct PackEnvelope {
    pub program: Program,

    pub mode: PackMode,

    pub targets: Vec<TargetEntry>,

    pub telemetry: btel_settings::artifact::ArtifactTelemetry,

    pub gc: crate::PackGc,

    pub log: crate::PackLog,
}
