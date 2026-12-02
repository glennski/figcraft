use std::path::PathBuf;

use reissbrett_engine::replica::{Part, ReplicaStore, Scope};

use super::FileReplicas;

struct Dir(PathBuf);

impl Dir {
    fn new(tag: &str) -> Dir {
        let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.subsec_nanos());
        let dir = std::env::temp_dir().join("reissbrett-replica-tests").join(format!("{tag}-{}-{nanos}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        Dir(dir)
    }
}

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn scope(server: &str) -> Scope {
    Scope { server: server.into(), account: "acct1".into() }
}

#[test]
fn what_is_kept_comes_back_and_each_server_and_account_has_its_own() {
    let dir = Dir::new("round");
    let store = FileReplicas::new(&dir.0);
    let (a, b) = (scope("https://one.test"), scope("https://two.test"));
    store.put(&a, "f1", Part::Data, b"first").unwrap();
    store.put(&a, "f1", Part::Meta, b"{}").unwrap();
    store.put(&a, "", Part::List, b"[]").unwrap();
    assert_eq!(store.get(&a, "f1", Part::Data).as_deref(), Some(b"first".as_slice()));
    assert_eq!(store.get(&a, "", Part::List).as_deref(), Some(b"[]".as_slice()));
    assert_eq!(store.get(&b, "f1", Part::Data), None, "another server's copies are not this one's");
    let other = Scope { account: "acct2".into(), ..a.clone() };
    assert_eq!(store.get(&other, "f1", Part::Data), None, "nor another account's");
    assert_eq!(store.files(&a), ["f1"]);
    // A newer copy replaces the older whole, and nothing of the staging is left.
    store.put(&a, "f1", Part::Data, b"second, longer").unwrap();
    assert_eq!(store.get(&a, "f1", Part::Data).as_deref(), Some(b"second, longer".as_slice()));
    let left: Vec<String> = std::fs::read_dir(dir.0.join(super::hash("https://one.test")).join("acct1").join("f1"))
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    assert!(left.iter().all(|n| n == "data.bin" || n == "meta.json"), "{left:?}");
    assert!(store.size(&a, "f1") >= b"second, longer".len() as u64);
}

#[test]
fn removing_a_file_or_an_account_takes_everything_of_it() {
    let dir = Dir::new("remove");
    let store = FileReplicas::new(&dir.0);
    let s = scope("https://one.test");
    for f in ["f1", "f2"] {
        store.put(&s, f, Part::Data, b"x").unwrap();
        store.put(&s, f, Part::Meta, b"{}").unwrap();
    }
    store.remove(&s, "f1");
    assert_eq!(store.files(&s), ["f2"]);
    store.remove_all(&s);
    assert!(store.files(&s).is_empty() && store.get(&s, "f2", Part::Data).is_none());
    // Nothing to remove is no failure.
    store.remove(&s, "f1");
    store.remove_all(&s);
}

#[test]
fn an_id_that_names_another_place_is_refused() {
    let dir = Dir::new("ids");
    let store = FileReplicas::new(&dir.0);
    let s = scope("https://one.test");
    for bad in ["../x", "a/b", "a\\b", "..", "a b", ""] {
        if !bad.is_empty() {
            assert!(store.put(&s, bad, Part::Data, b"x").is_err(), "{bad:?}");
        }
        assert!(store.get(&s, bad, Part::Data).is_none());
    }
    let evil = Scope { account: "../..".into(), ..s };
    assert!(store.put(&evil, "f", Part::Data, b"x").is_err());
    assert!(std::fs::read_dir(&dir.0).unwrap().next().is_none(), "nothing was made anywhere");
}

#[cfg(unix)]
#[test]
fn copies_are_readable_by_their_owner_only() {
    use std::os::unix::fs::PermissionsExt;
    let dir = Dir::new("mode");
    let store = FileReplicas::new(&dir.0);
    let s = scope("https://one.test");
    store.put(&s, "f1", Part::Data, b"x").unwrap();
    let folder = dir.0.join(super::hash("https://one.test")).join("acct1").join("f1");
    assert_eq!(std::fs::metadata(&folder).unwrap().permissions().mode() & 0o077, 0);
    assert_eq!(std::fs::metadata(folder.join("data.bin")).unwrap().permissions().mode() & 0o077, 0);
}
