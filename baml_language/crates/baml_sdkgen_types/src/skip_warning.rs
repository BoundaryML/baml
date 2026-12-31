use crate::Name;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SkipWarning {
    pub fqn: String,
    pub local: bool,
    pub reason: String,
}

impl SkipWarning {
    pub fn new(name: &Name, reason: impl Into<String>) -> Self {
        Self {
            fqn: name.to_string(),
            local: name.is_local(),
            reason: reason.into(),
        }
    }

    pub fn member(owner: &Name, member: &str, reason: impl Into<String>) -> Self {
        Self {
            fqn: format!("{owner}.{member}"),
            local: owner.is_local(),
            reason: reason.into(),
        }
    }
}
