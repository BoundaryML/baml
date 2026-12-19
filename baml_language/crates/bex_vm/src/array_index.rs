#[inline]
fn count_from_end(index: i64, len: usize) -> Option<i64> {
    let len_i64 = i64::try_from(len).ok()?;
    Some(if index < 0 { index + len_i64 } else { index })
}

pub(crate) fn resolve_index(index: i64, len: usize) -> Option<usize> {
    usize::try_from(count_from_end(index, len)?)
        .ok()
        .filter(|&i| i < len)
}

pub(crate) fn resolve_insert_index(index: i64, len: usize) -> Option<usize> {
    usize::try_from(count_from_end(index, len)?)
        .ok()
        .filter(|&i| i <= len)
}

pub(crate) fn resolve_slice_bound(bound: i64, len: usize) -> usize {
    let len_i64 = i64::try_from(len).unwrap_or(i64::MAX);
    let resolved = if bound < 0 { bound + len_i64 } else { bound };
    usize::try_from(resolved.clamp(0, len_i64)).unwrap_or(len)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolve_index_positive_in_bounds() {
        assert_eq!(resolve_index(0, 3), Some(0));
        assert_eq!(resolve_index(2, 3), Some(2));
    }

    #[test]
    fn resolve_index_negative_counts_from_end() {
        assert_eq!(resolve_index(-1, 3), Some(2));
        assert_eq!(resolve_index(-3, 3), Some(0));
    }

    #[test]
    fn resolve_index_out_of_bounds_is_none() {
        assert_eq!(resolve_index(3, 3), None);
        assert_eq!(resolve_index(-4, 3), None);
        assert_eq!(resolve_index(0, 0), None);
        assert_eq!(resolve_index(-1, 0), None);
        assert_eq!(resolve_index(i64::MAX, 3), None);
        assert_eq!(resolve_index(i64::MIN, 3), None);
    }

    #[test]
    fn resolve_insert_index_allows_the_end_slot() {
        assert_eq!(resolve_insert_index(0, 3), Some(0));
        assert_eq!(resolve_insert_index(3, 3), Some(3));
        assert_eq!(resolve_insert_index(0, 0), Some(0));
        assert_eq!(resolve_insert_index(-1, 3), Some(2));
        assert_eq!(resolve_insert_index(-3, 3), Some(0));
    }

    #[test]
    fn resolve_insert_index_out_of_range_is_none() {
        assert_eq!(resolve_insert_index(4, 3), None);
        assert_eq!(resolve_insert_index(-4, 3), None);
        assert_eq!(resolve_insert_index(-1, 0), None);
        assert_eq!(resolve_insert_index(i64::MAX, 3), None);
        assert_eq!(resolve_insert_index(i64::MIN, 3), None);
    }

    #[test]
    fn resolve_slice_bound_counts_from_end_and_clamps() {
        assert_eq!(resolve_slice_bound(1, 4), 1);
        assert_eq!(resolve_slice_bound(-2, 4), 2);
        assert_eq!(resolve_slice_bound(-100, 4), 0);
        assert_eq!(resolve_slice_bound(100, 4), 4);
        assert_eq!(resolve_slice_bound(0, 0), 0);
        assert_eq!(resolve_slice_bound(i64::MIN, 4), 0);
        assert_eq!(resolve_slice_bound(i64::MAX, 4), 4);
    }
}
