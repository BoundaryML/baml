use std::ops::{Bound, Deref, DerefMut, Index, IndexMut, RangeBounds};

use bex_vm_types::{StackIndex, Value};

use crate::{VmPanic, vec_ext::CopyVecExt, vm::frame_stack::ThreadStackBudget};

#[derive(Default)]
pub struct EvalStack {
    values: Vec<Value>,
    pending_panic: Option<VmPanic>,
    budget: ThreadStackBudget,
    #[cfg(test)]
    pub(crate) refuse_next_growth: bool,
}

impl EvalStack {
    pub(crate) fn new(budget: ThreadStackBudget) -> Self {
        Self {
            values: Vec::new(),
            pending_panic: None,
            budget,
            #[cfg(test)]
            refuse_next_growth: false,
        }
    }

    pub fn capacity(&self) -> usize {
        self.values.capacity()
    }

    pub fn try_push(&mut self, value: Value) -> Result<(), VmPanic> {
        self.try_reserve(1)?;
        self.values.push(value);
        Ok(())
    }

    #[allow(clippy::inline_always, unsafe_code)]
    #[inline(always)]
    #[must_use]
    pub(crate) fn push_within_capacity(&mut self, value: Value) -> bool {
        let len = self.values.len();
        if len == self.values.capacity() {
            return false;
        }
        unsafe {
            self.values.as_mut_ptr().add(len).write(value);
            self.values.set_len(len + 1);
        }
        true
    }

    #[allow(clippy::inline_always, unsafe_code)]
    #[inline(always)]
    pub(crate) unsafe fn push_reserved(&mut self, value: Value) {
        let len = self.values.len();
        debug_assert!(
            len < self.values.capacity(),
            "operand push past reserved capacity"
        );
        unsafe {
            self.values.as_mut_ptr().add(len).write(value);
            self.values.set_len(len + 1);
        }
    }

    #[allow(clippy::inline_always)]
    #[inline(always)]
    pub(crate) fn raw_parts(&mut self) -> (*mut Value, usize, usize) {
        (
            self.values.as_mut_ptr(),
            self.values.len(),
            self.values.capacity(),
        )
    }

    #[allow(clippy::inline_always, unsafe_code)]
    #[inline(always)]
    pub(crate) unsafe fn set_len(&mut self, len: usize) {
        debug_assert!(len <= self.values.capacity());
        unsafe { self.values.set_len(len) };
    }

    pub fn push(&mut self, value: Value) {
        if self.pending_panic.is_none() {
            self.pending_panic = self.try_push(value).err();
        }
    }

    pub(crate) fn take_pending_panic(&mut self) -> Option<VmPanic> {
        self.pending_panic.take()
    }

    pub(crate) fn try_extend(
        &mut self,
        values: impl IntoIterator<Item = Value, IntoIter: ExactSizeIterator>,
    ) -> Result<(), VmPanic> {
        let values = values.into_iter();
        self.try_reserve(values.len())?;
        for value in values {
            self.try_push(value)?;
        }
        Ok(())
    }

    #[inline]
    pub(crate) fn try_resize(&mut self, len: usize, value: Value) -> Result<(), VmPanic> {
        self.try_reserve(len.saturating_sub(self.len()))?;
        self.values.resize(len, value);
        Ok(())
    }

    #[inline]
    pub(crate) fn try_reserve(&mut self, additional: usize) -> Result<(), VmPanic> {
        self.budget.try_reserve(
            &mut self.values,
            additional,
            #[cfg(test)]
            &mut self.refuse_next_growth,
        )
    }

    pub(crate) fn try_insert(&mut self, index: usize, value: Value) -> Result<(), VmPanic> {
        self.try_reserve(1)?;
        self.values.insert(index, value);
        Ok(())
    }

    pub(crate) fn as_slice(&self) -> &[Value] {
        &self.values
    }

    pub fn truncate(&mut self, len: usize) {
        self.values.truncate(len);
    }

    pub(crate) fn drain(
        &mut self,
        range: impl RangeBounds<StackIndex>,
    ) -> std::vec::Drain<'_, Value> {
        self.values.drain(raw_bounds(range))
    }
}

impl Drop for EvalStack {
    fn drop(&mut self) {
        self.budget
            .release(self.values.capacity() * size_of::<Value>());
    }
}

#[allow(unsafe_code, clippy::inline_always)]
impl CopyVecExt<Value> for EvalStack {
    #[inline(always)]
    unsafe fn replace_top_n<const N: usize>(&mut self, value: Value) {
        unsafe { self.values.replace_top_n::<N>(value) };
    }

    #[inline(always)]
    unsafe fn replace_top_n_dynamic(&mut self, n: usize, value: Value) {
        unsafe { self.values.replace_top_n_dynamic(n, value) };
    }

    #[inline(always)]
    unsafe fn truncate_suffix(&mut self, n: usize) {
        unsafe { self.values.truncate_suffix(n) };
    }
}

fn raw_bounds(range: impl RangeBounds<StackIndex>) -> (Bound<usize>, Bound<usize>) {
    (
        range.start_bound().map(|index| index.raw()),
        range.end_bound().map(|index| index.raw()),
    )
}

impl Deref for EvalStack {
    type Target = [Value];
    fn deref(&self) -> &Self::Target {
        &self.values
    }
}
impl DerefMut for EvalStack {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.values
    }
}
impl Index<StackIndex> for EvalStack {
    type Output = Value;
    fn index(&self, index: StackIndex) -> &Self::Output {
        &self.values[index.raw()]
    }
}
impl IndexMut<StackIndex> for EvalStack {
    fn index_mut(&mut self, index: StackIndex) -> &mut Self::Output {
        &mut self.values[index.raw()]
    }
}
macro_rules! typed_range_index {
    ($($range:ty),* $(,)?) => {$(
        impl Index<$range> for EvalStack {
            type Output = [Value];
            fn index(&self, range: $range) -> &Self::Output { self.values.index(raw_bounds(range)) }
        }
        impl IndexMut<$range> for EvalStack {
            fn index_mut(&mut self, range: $range) -> &mut Self::Output { self.values.index_mut(raw_bounds(range)) }
        }
    )*};
}
typed_range_index!(
    std::ops::Range<StackIndex>,
    std::ops::RangeFrom<StackIndex>,
    std::ops::RangeTo<StackIndex>,
    std::ops::RangeFull,
    std::ops::RangeInclusive<StackIndex>,
    std::ops::RangeToInclusive<StackIndex>,
);
impl<'a> IntoIterator for &'a mut EvalStack {
    type Item = &'a mut Value;
    type IntoIter = std::slice::IterMut<'a, Value>;
    fn into_iter(self) -> Self::IntoIter {
        self.values.iter_mut()
    }
}

pub(crate) trait EvalStackTrait {
    fn ensure_pop(&mut self) -> Value;
    fn ensure_stack_top(&self) -> StackIndex;
    fn ensure_slot_from_top(&self, index_from_top: usize) -> StackIndex;
    fn get_at(&self, idx: StackIndex) -> Value;
    fn set_at(&mut self, idx: StackIndex, v: Value);
}

impl EvalStackTrait for EvalStack {
    #[allow(clippy::inline_always)]
    #[inline(always)]
    fn ensure_pop(&mut self) -> Value {
        let new_len = self.values.len() - 1;
        #[allow(unsafe_code)]
        unsafe {
            self.values.set_len(new_len);
            std::ptr::read(self.values.as_ptr().add(new_len))
        }
    }

    #[allow(clippy::inline_always)]
    #[inline(always)]
    fn ensure_stack_top(&self) -> StackIndex {
        self.ensure_slot_from_top(0)
    }

    #[allow(clippy::inline_always)]
    #[inline(always)]
    fn ensure_slot_from_top(&self, index_from_top: usize) -> StackIndex {
        #[allow(unsafe_code)]
        unsafe {
            StackIndex::from_raw(self.values.len().unchecked_sub(index_from_top + 1))
        }
    }

    #[allow(clippy::inline_always, unsafe_code)]
    #[inline(always)]
    fn get_at(&self, idx: StackIndex) -> Value {
        unsafe { *self.values.get_unchecked(idx.raw()) }
    }

    #[allow(clippy::inline_always, unsafe_code)]
    #[inline(always)]
    fn set_at(&mut self, idx: StackIndex, v: Value) {
        unsafe {
            *self.values.get_unchecked_mut(idx.raw()) = v;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[allow(unsafe_code)]
    fn operand_replacements_preserve_prefix_capacity_and_budget() {
        let mut stack = EvalStack::default();
        stack
            .try_extend([
                Value::int(10),
                Value::int(20),
                Value::int(30),
                Value::int(40),
            ])
            .unwrap();
        let capacity = stack.capacity();
        let ptr = stack.as_ptr();
        unsafe {
            stack.replace_top_n::<1>(Value::int(41));
            stack.replace_top_n::<2>(Value::int(50));
            assert_eq!(
                stack
                    .iter()
                    .map(|value| value.as_int().unwrap())
                    .collect::<Vec<_>>(),
                [10, 20, 50]
            );
            stack.replace_top_n_dynamic(3, Value::int(80));
            assert_eq!(stack.len(), 1);
            assert_eq!(stack[StackIndex::from_raw(0)], Value::int(80));
            stack.truncate_suffix(0);
            stack.truncate_suffix(1);
        }
        assert!(stack.is_empty());
        assert_eq!(stack.capacity(), capacity);
        assert_eq!(stack.as_ptr(), ptr);
    }
}
