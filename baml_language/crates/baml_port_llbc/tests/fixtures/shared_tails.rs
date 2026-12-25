//! A `match` where some arms return, and the rest go on to shared code.
use std::cmp::Ordering;
use std::io;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

/// In place of `std::fs::Metadata`, which only native code can make.
pub struct Metadata {
    at: SystemTime,
}
impl Metadata {
    fn modified(&self) -> io::Result<SystemTime> {
        Ok(self.at)
    }
    fn accessed(&self) -> io::Result<SystemTime> {
        Ok(self.at)
    }
    fn created(&self) -> io::Result<SystemTime> {
        Ok(self.at)
    }
}

#[derive(Clone, Debug)]
pub struct Haystack {
    path: PathBuf,
}
impl Haystack {
    pub fn path(&self) -> &Path {
        &self.path
    }
    fn metadata(&self) -> io::Result<Metadata> {
        let len = self.path.as_os_str().len() as u64;
        if len > 1 {
            return Err(io::ErrorKind::NotFound.into());
        }
        Ok(Metadata { at: SystemTime::UNIX_EPOCH + Duration::from_secs(len) })
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SortModeKind {
    Path,
    LastModified,
    LastAccessed,
    Created,
}
#[derive(Clone, Debug)]
pub struct SortMode {
    reverse: bool,
    kind: SortModeKind,
}
pub struct HiArgs {
    sort: Option<SortMode>,
}
impl HiArgs {
    pub fn sort<'a, I>(&self, haystacks: I) -> Box<dyn Iterator<Item = Haystack> + 'a>
    where
        I: Iterator<Item = Haystack> + 'a,
    {
        fn attach_timestamps(
            haystacks: impl Iterator<Item = Haystack>,
            get: impl Fn(&Metadata) -> io::Result<SystemTime>,
        ) -> impl Iterator<Item = (Haystack, Option<SystemTime>)> {
            haystacks.map(move |s| {
                let time = s.metadata().and_then(|m| get(&m)).ok();
                (s, time)
            })
        }

        let Some(ref sort) = self.sort else { return Box::new(haystacks) };
        let mut with_timestamps: Vec<_> = match sort.kind {
            SortModeKind::Path if !sort.reverse => return Box::new(haystacks),
            SortModeKind::Path => {
                let mut haystacks = haystacks.collect::<Vec<Haystack>>();
                haystacks.sort_by(|ref h1, ref h2| h1.path().cmp(h2.path()).reverse());
                return Box::new(haystacks.into_iter());
            }
            SortModeKind::LastModified => {
                attach_timestamps(haystacks, |md| md.modified()).collect()
            }
            SortModeKind::LastAccessed => {
                attach_timestamps(haystacks, |md| md.accessed()).collect()
            }
            SortModeKind::Created => attach_timestamps(haystacks, |md| md.created()).collect(),
        };
        with_timestamps.sort_by(|(_, t1), (_, t2)| {
            let ordering = match (*t1, *t2) {
                (Some(t1), Some(t2)) => t1.cmp(&t2),
                (Some(_), None) => Ordering::Less,
                (None, Some(_)) => Ordering::Greater,
                (None, None) => Ordering::Equal,
            };
            if sort.reverse {
                ordering.reverse()
            } else {
                ordering
            }
        });
        Box::new(with_timestamps.into_iter().map(|(s, _)| s))
    }
}

fn names(kind: Option<(SortModeKind, bool)>, paths: &[&str]) -> Vec<String> {
    let args = HiArgs { sort: kind.map(|(kind, reverse)| SortMode { reverse, kind }) };
    let hs = paths.iter().map(|p| Haystack { path: PathBuf::from(p) });
    args.sort(hs).map(|h| h.path().display().to_string()).collect()
}

#[test]
fn sorts() {
    assert_eq!(names(None, &["b", "a"]), ["b", "a"]);
    assert_eq!(names(Some((SortModeKind::Path, true)), &["a", "c", "b"]), ["c", "b", "a"]);
    let m = Some((SortModeKind::LastModified, false));
    assert_eq!(names(m, &["/nope", "/"]), ["/", "/nope"]);
    let m = Some((SortModeKind::LastModified, true));
    assert_eq!(names(m, &["/", "/nope"]), ["/nope", "/"]);
}
