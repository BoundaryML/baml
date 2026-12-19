use crate::RetainedFootprint;

pub struct BuilderState {
    pub id: u64,
    pub name: String,
    pub fields: Vec<BuilderField>,
    pub frozen: bool,
}

#[derive(Clone)]
pub struct BuilderField {
    pub name: String,
    pub root_index: usize,
    pub skip: bool,
    pub json: JsonAttrs,
    pub redact: bool,
}

#[derive(Clone, Default)]
pub struct JsonAttrs {
    pub rename: Option<String>,
    pub flatten: bool,
    pub fallback: bool,
    pub omit_null: bool,
}

impl RetainedFootprint for BuilderState {
    fn retained_bytes(&self) -> usize {
        self.name.capacity()
            + self.fields.capacity() * size_of::<BuilderField>()
            + self
                .fields
                .iter()
                .map(|field| field.name.capacity())
                .sum::<usize>()
    }
}
