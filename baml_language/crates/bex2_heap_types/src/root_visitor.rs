use crate::Value;

pub trait RootVisitor {
    #[expect(unsafe_code)]
    unsafe fn visit_word(&mut self, slot: *mut usize);

    #[expect(unsafe_code)]
    unsafe fn visit_value(&mut self, slot: *mut Value, in_frame: bool);

    #[inline]
    fn is_minor_gc(&self) -> bool {
        false
    }

    #[inline]
    fn is_nursery_addr(&self, _addr: usize) -> bool {
        false
    }
}
