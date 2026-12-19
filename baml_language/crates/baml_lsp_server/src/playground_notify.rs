use baml_ide::{ParamSchema, TypeSchema};
use serde::Serialize;

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FunctionInfo {
    pub name: String,
    pub kind: FunctionKind,
    pub origin: FunctionOrigin,
    pub signature: String,
    pub source_position: FunctionSourcePosition,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub capabilities: Option<LlmCapabilities>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub params: Option<Vec<ParamSchema>>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FunctionSourcePosition {
    pub file: String,
    pub line: u32,
    pub column: u32,
}

#[derive(Debug, Clone, Copy, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum FunctionKind {
    Llm,
    Expr,
}

#[derive(Debug, Clone, Copy, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum FunctionOrigin {
    UserDefined,
    Companion,
    Internal,
    AutoDerive,
}

impl From<baml_ide::FunctionOrigin> for FunctionOrigin {
    fn from(origin: baml_ide::FunctionOrigin) -> Self {
        match origin {
            baml_ide::FunctionOrigin::UserDefined => Self::UserDefined,
            baml_ide::FunctionOrigin::Companion => Self::Companion,
            baml_ide::FunctionOrigin::Internal => Self::Internal,
            baml_ide::FunctionOrigin::AutoDerive => Self::AutoDerive,
        }
    }
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LlmCapabilities {
    pub render_prompt: bool,
    pub build_request: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub client_name: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProjectDiagnostic {
    pub severity: &'static str,
    pub message: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProjectUpdate {
    pub is_bex_current: bool,
    pub generation: u64,
    pub functions: Vec<FunctionInfo>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub types: Option<std::collections::BTreeMap<String, TypeSchema>>,
    pub diagnostics: Vec<ProjectDiagnostic>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProjectEntry {
    pub path: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum PlaygroundNotification {
    #[serde(rename_all = "camelCase")]
    ListProjects { projects: Vec<ProjectEntry> },
    #[serde(rename_all = "camelCase")]
    UpdateProject {
        project: String,
        update: ProjectUpdate,
    },
    #[serde(rename_all = "camelCase")]
    OpenPlayground {
        project: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        function_name: Option<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        test_name: Option<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        testset_name: Option<String>,
    },
    #[serde(rename_all = "camelCase")]
    ControlFlowGraphResult {
        function_name: String,
        graph: Option<serde_json::Value>,
        #[serde(skip_serializing_if = "Option::is_none")]
        request_id: Option<u32>,
    },
    #[serde(rename_all = "camelCase")]
    CursorContext { context: serde_json::Value },
    #[serde(rename_all = "camelCase")]
    TestCollectionResult {
        project: String,
        generation: u64,
        call_id: u64,
        data: Vec<u8>,
        #[serde(skip_serializing_if = "Option::is_none")]
        expand_error: Option<TestExpandError>,
    },
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TestExpandError {
    pub testset_name: String,
    pub message: String,
}

pub fn build_project_update(
    db: &baml_db::ProjectDatabase,
    package: baml_db::SourceRoot,
    is_bex_current: bool,
    generation: u64,
    diagnostics: Vec<ProjectDiagnostic>,
) -> ProjectUpdate {
    let listing = baml_ide::list_functions_with_metadata(db, package);

    let functions = listing
        .functions
        .into_iter()
        .map(|f| FunctionInfo {
            name: f.name,
            signature: f.signature,
            source_position: FunctionSourcePosition {
                file: f.source_position.file,
                line: f.source_position.line,
                column: f.source_position.column,
            },
            kind: if f.is_llm {
                FunctionKind::Llm
            } else {
                FunctionKind::Expr
            },
            origin: f.origin.into(),
            capabilities: if f.is_llm {
                Some(LlmCapabilities {
                    render_prompt: true,
                    build_request: true,
                    client_name: f.client_name,
                })
            } else {
                None
            },
            params: f.params,
        })
        .collect();

    ProjectUpdate {
        is_bex_current,
        generation,
        functions,
        types: Some(listing.types),
        diagnostics,
    }
}

pub fn flatten_diagnostics(
    documents: &[baml_lsp::diagnostics::PublishableDocument],
) -> Vec<ProjectDiagnostic> {
    baml_lsp::diagnostics::playground_diagnostics(documents)
        .map(|(severity, message)| ProjectDiagnostic { severity, message })
        .collect()
}
