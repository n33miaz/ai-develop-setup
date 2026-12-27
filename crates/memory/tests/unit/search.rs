//! Where the index of the `memory` engine lives.

use super::*;
use ads_private_dir::ControlDir;
use ads_storage::cipher::{CipherError, KeyId, KeyProvider, SecretKey};

struct Keys;

impl KeyProvider for Keys {
    fn current(&self) -> Result<(KeyId, SecretKey), CipherError> {
        Ok((KeyId::new("memory-1")?, SecretKey::new(&[7; 32])))
    }
    fn by_id(&self, _: &KeyId) -> Result<SecretKey, CipherError> {
        Ok(SecretKey::new(&[7; 32]))
    }
}

#[test]
fn the_index_has_no_file_and_keeps_its_journal_and_temporaries_in_memory() {
    let folder = crate::folder::create("index");
    let store = Store::open(
        &folder.join("memory.db"),
        &ControlDir::open_user_owned(&folder, false).unwrap(),
        Box::new(Keys),
        Box::new(|folder: &str| Some(folder.to_owned())),
        Duration::from_secs(10),
    )
    .unwrap();

    let index = Index::build(&store, &Filter::default(), None, Duration::from_secs(60)).unwrap();

    let pragma = |name| {
        let read = |row: &rusqlite::Row<'_>| row.get::<_, rusqlite::types::Value>(0);
        index.connection.pragma_query_value(None, name, read)
    };
    assert_eq!(index.connection.path(), Some(""));
    // A temporary database on disk also has no path, but its journal is not in memory.
    assert_eq!(pragma("journal_mode").unwrap(), "memory".to_owned().into());
    assert_eq!(pragma("temp_store").unwrap(), 2_i64.into());
}
