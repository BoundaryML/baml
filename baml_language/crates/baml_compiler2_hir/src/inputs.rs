#[salsa::input]
pub struct SeededThrowFacts {
    #[returns(ref)]
    pub by_file: std::collections::HashMap<
        baml_base::SourceFile,
        Vec<baml_type::throw_facts::FunctionThrowFacts<baml_type::PathName>>,
    >,
}

#[salsa::input]
pub struct SeededCallableThrows {
    #[returns(ref)]
    pub by_file: std::collections::HashMap<
        baml_base::SourceFile,
        std::collections::BTreeMap<u32, baml_type::Ty<baml_type::PathName>>,
    >,
}

#[salsa::input]
pub struct LangRootsInput {
    #[returns(clone)]
    pub roots: baml_base::LangRoots,
}

#[salsa::input]
pub struct SeededStdlibInterface {
    #[returns(ref)]
    pub by_package: std::collections::BTreeMap<String, Vec<u8>>,
}
