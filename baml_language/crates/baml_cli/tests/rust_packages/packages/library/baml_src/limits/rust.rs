use std::sync::{Arc, Mutex, PoisonError};

use baml_library::{AsyncBaml, Baml, Func, Handle, Map, Ref, Str, Throws, impls, root::limits::Item};

use crate::Package;

static ENTRIES: Mutex<i64> = Mutex::new(0);

pub struct Entry;

impl impls::root::limits::Entry for Entry {
    fn add() -> Arc<Self> {
        *ENTRIES.lock().unwrap_or_else(PoisonError::into_inner) += 1;
        Arc::new(Self)
    }
}

impl Drop for Entry {
    fn drop(&mut self) {
        *ENTRIES.lock().unwrap_or_else(PoisonError::into_inner) -= 1;
    }
}

static GATE: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

pub struct Waiter;

impl impls::root::limits::Waiter for Waiter {
    fn add() -> Arc<Self> {
        Arc::new(Self)
    }
}

impl Drop for Waiter {
    fn drop(&mut self) {
        while GATE.try_lock().is_err() {
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
    }
}

pub struct Bomb;

impl impls::root::limits::Bomb for Bomb {
    fn make() -> Arc<Self> {
        Arc::new(Self)
    }
}

impl Drop for Bomb {
    fn drop(&mut self) {
        panic!("a bomb went off, as the test wants");
    }
}

impl impls::root::limits::Namespace for Package {
    type Bomb = Bomb;
    type Entry = Entry;
    type Waiter = Waiter;

    fn use_stack(kilobytes: i64) -> i64 {
        let mut block = [0_u8; 1024];
        std::hint::black_box(&mut block)[7] = 1;
        match kilobytes {
            0 => 0,
            _ => i64::from(block[7]) + Self::use_stack(kilobytes - 1),
        }
    }

    fn wrong_entries(numbers: Ref<'_, Map<i64, Str>>, times: i64) -> i64 {
        let entries = (0..times).flat_map(|_| numbers.iter());
        entries
            .filter(|(key, value)| value.parse() != Ok(*key))
            .count() as i64
    }

    fn make_zeros(baml: &mut Baml<'_>, count: i64) -> i64 {
        let zeros = baml.alloc_bytes_zeroed(count as usize);
        baml.get(&zeros).keep().len() as i64
    }

    fn keys(numbers: Ref<'_, Map<i64, Str>>) -> Vec<i64> {
        numbers.iter().map(|(key, _)| key).collect()
    }

    fn make_items(baml: &mut Baml<'_>, count: i64) -> i64 {
        let _entries = ENTRIES.lock().unwrap_or_else(PoisonError::into_inner);
        for id in 0..count {
            Item::new(baml, id);
            baml.allow_gc();
        }
        count
    }

    async fn hold_gate_and_call<'s>(
        baml: &mut AsyncBaml<'s>,
        f: Handle<'s, Func<(), ()>>,
    ) -> Result<i64, Throws> {
        let _gate = GATE.lock().await;
        let _ = baml.call(&f, ()).await;
        Ok(1)
    }

    fn entries() -> i64 {
        *ENTRIES.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn panic_with_bomb() -> i64 {
        std::panic::panic_any(Bomb)
    }
}
