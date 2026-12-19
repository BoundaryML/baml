#[derive(Debug, Clone)]
pub struct TypeValue {
    pub ty: crate::RealizedTy,
}

impl TypeValue {
    pub fn new(ty: crate::RealizedTy) -> Self {
        Self { ty }
    }
}
