//! Keeps MCP server / custom agent environment and header values out of the SQLite
//! file: the database stores `keychain:<key>` references, and ONE OS keychain item
//! (`settings-secrets`, same service as the API keys) holds a JSON map of key to
//! value. One item means one keychain prompt on macOS, not one per value. The map is
//! read once per process and cached; it is written back only when a value changes.
//! Everything above the database sees plain values: `Db::settings` resolves and
//! `Db::put_settings` externalizes.
//!
//! If the keychain is unavailable a value stays in the database as plaintext (with a
//! warning) so nothing is lost.

use crate::model::Settings;
use parking_lot::Mutex;
use std::collections::BTreeMap;

const REF_PREFIX: &str = "keychain:";

/// A `keychain:` reference the vault couldn't resolve. Such values are dropped rather than
/// handed to an MCP server or agent as if they were the secret.
pub(crate) fn is_unresolved(value: &str) -> bool {
    value.starts_with(REF_PREFIX)
}
const ACCOUNT_PREFIX: &str = "secret/";
const VAULT_ACCOUNT: &str = "settings-secrets";

pub trait SecretStore: Send + Sync {
    fn set(&self, account: &str, value: &str) -> anyhow::Result<()>;
    /// `Ok(None)` = no such entry; `Err` = the keychain couldn't be read.
    fn get(&self, account: &str) -> anyhow::Result<Option<String>>;
    fn delete(&self, account: &str);
}

#[cfg_attr(test, allow(dead_code))]
pub struct Keyring;

impl SecretStore for Keyring {
    fn set(&self, account: &str, value: &str) -> anyhow::Result<()> {
        use anyhow::Context;
        keyring::Entry::new(crate::accounts::KEYRING_SERVICE, account)?
            .set_password(value)
            .context("saving to the OS keychain")
    }
    fn get(&self, account: &str) -> anyhow::Result<Option<String>> {
        let entry = keyring::Entry::new(crate::accounts::KEYRING_SERVICE, account)?;
        match entry.get_password() {
            Ok(v) => Ok(Some(v)),
            Err(keyring::Error::NoEntry) => Ok(None),
            Err(e) => Err(e.into()),
        }
    }
    fn delete(&self, account: &str) {
        if let Ok(e) = keyring::Entry::new(crate::accounts::KEYRING_SERVICE, account) {
            let _ = e.delete_credential();
        }
    }
}

/// Where a headless host keeps its secrets instead of the OS keychain (see
/// [`use_file_secrets`]).
static FILE_SECRETS: std::sync::OnceLock<std::path::PathBuf> = std::sync::OnceLock::new();
/// Set once a store was chosen: after that, [`use_file_secrets`] is too late.
static STORE_PICKED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Keeps secrets (account API keys, MCP values) in the file `path` instead of the OS keychain.
/// For a headless server, which usually has no keychain. Call it once, before opening the
/// core; the desktop app never does. `KVISTCODE_SECRETS=memory` still wins (tests).
pub fn use_file_secrets(path: std::path::PathBuf) -> anyhow::Result<()> {
    if STORE_PICKED.load(std::sync::atomic::Ordering::SeqCst) {
        anyhow::bail!("the secret store was already chosen; call this before opening the core");
    }
    FILE_SECRETS
        .set(path)
        .map_err(|_| anyhow::anyhow!("the secret file was already set"))
}

/// The OS keychain, or memory under `cargo test`.
fn pick_store() -> Box<dyn SecretStore> {
    STORE_PICKED.store(true, std::sync::atomic::Ordering::SeqCst);
    #[cfg(test)]
    {
        Box::new(Memory::default())
    }
    #[cfg(not(test))]
    {
        // Integration tests link the library without `cfg(test)`: this switch keeps
        // them off the real keychain (it would pop up "create a new keyring").
        // The desktop crate's tests turn on `memory-secrets` for the same reason.
        if cfg!(feature = "memory-secrets")
            || std::env::var_os("KVISTCODE_SECRETS").is_some_and(|v| v == "memory")
        {
            Box::new(Memory::default())
        } else if let Some(path) = FILE_SECRETS.get() {
            // Share one FileStore between `vault()` and `key_store()` so concurrent saves
            // serialize through the same mutex instead of clobbering `secrets.json`.
            static FILE: std::sync::OnceLock<std::sync::Arc<FileStore>> =
                std::sync::OnceLock::new();
            let store = FILE.get_or_init(|| std::sync::Arc::new(FileStore::new(path.clone())));
            Box::new(store.clone())
        } else {
            Box::new(Keyring)
        }
    }
}

/// The vault the database uses (backed by memory under `cargo test`).
pub(crate) fn vault() -> &'static Vault {
    static V: std::sync::OnceLock<Vault> = std::sync::OnceLock::new();
    V.get_or_init(|| Vault::new(pick_store()))
}

/// Where account API keys are kept, one entry per account (memory under tests, like the vault).
pub(crate) fn key_store() -> &'static dyn SecretStore {
    static S: std::sync::OnceLock<Box<dyn SecretStore>> = std::sync::OnceLock::new();
    S.get_or_init(pick_store).as_ref()
}

/// The single keychain item, cached in memory.
pub struct Vault {
    store: Box<dyn SecretStore>,
    cache: Mutex<Option<BTreeMap<String, String>>>,
}

impl Vault {
    pub fn new(store: Box<dyn SecretStore>) -> Self {
        Vault {
            store,
            cache: Mutex::new(None),
        }
    }

    /// The cached map; a failed keychain read is an error and is never cached.
    fn load(&self) -> anyhow::Result<parking_lot::MappedMutexGuard<'_, BTreeMap<String, String>>> {
        let mut g = self.cache.lock();
        if g.is_none() {
            let map = match self.store.get(VAULT_ACCOUNT)? {
                None => BTreeMap::new(),
                Some(j) => serde_json::from_str(&j)
                    .map_err(|e| anyhow::anyhow!("the keychain item isn't readable: {e}"))?,
            };
            *g = Some(map);
        }
        Ok(parking_lot::MutexGuard::map(g, |o| {
            o.as_mut().expect("loaded")
        }))
    }

    fn get(&self, key: &str) -> anyhow::Result<Option<String>> {
        Ok(self.load()?.get(key).cloned())
    }

    /// Makes the stored map exactly `next`; writes only if it differs.
    fn replace(&self, next: BTreeMap<String, String>) -> anyhow::Result<()> {
        if *self.load()? == next {
            return Ok(());
        }
        if next.is_empty() {
            self.store.delete(VAULT_ACCOUNT);
        } else {
            self.store
                .set(VAULT_ACCOUNT, &serde_json::to_string(&next)?)?;
        }
        *self.cache.lock() = Some(next);
        Ok(())
    }
}

/// An in-memory store: used by unit tests and, via `KVISTCODE_SECRETS=memory`, by the
/// integration tests, so none of them ever reach the user's real OS keychain.
#[derive(Default)]
pub struct Memory(pub parking_lot::Mutex<std::collections::HashMap<String, String>>);

impl SecretStore for Memory {
    fn set(&self, account: &str, value: &str) -> anyhow::Result<()> {
        self.0.lock().insert(account.into(), value.into());
        Ok(())
    }
    fn get(&self, account: &str) -> anyhow::Result<Option<String>> {
        Ok(self.0.lock().get(account).cloned())
    }
    fn delete(&self, account: &str) {
        self.0.lock().remove(account);
    }
}

/// Secrets in one JSON file (account to value), for hosts without an OS keychain. Created
/// owner-only (`0600` on Unix) and replaced atomically; values are never logged. A file that
/// can't be read or parsed is an error, and is never overwritten.
pub struct FileStore {
    path: std::path::PathBuf,
    /// One read-modify-write at a time.
    lock: Mutex<()>,
}

impl FileStore {
    pub fn new(path: std::path::PathBuf) -> Self {
        FileStore {
            path,
            lock: Mutex::new(()),
        }
    }

    fn read(&self) -> anyhow::Result<BTreeMap<String, String>> {
        match std::fs::read(&self.path) {
            Ok(bytes) => serde_json::from_slice(&bytes).map_err(|_| {
                anyhow::anyhow!("the secrets file {} isn't readable", self.path.display())
            }),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(BTreeMap::new()),
            Err(e) => Err(anyhow::anyhow!(
                "reading the secrets file {}: {e}",
                self.path.display()
            )),
        }
    }

    fn write(&self, map: &BTreeMap<String, String>) -> anyhow::Result<()> {
        use anyhow::Context;
        crate::local_mcp::write_private_atomic(&self.path, &serde_json::to_vec_pretty(map)?)
            .with_context(|| format!("saving the secrets file {}", self.path.display()))
    }
}

impl SecretStore for FileStore {
    fn set(&self, account: &str, value: &str) -> anyhow::Result<()> {
        let _one = self.lock.lock();
        let mut map = self.read()?;
        map.insert(account.into(), value.into());
        self.write(&map)
    }
    fn get(&self, account: &str) -> anyhow::Result<Option<String>> {
        let _one = self.lock.lock();
        Ok(self.read()?.get(account).cloned())
    }
    fn delete(&self, account: &str) {
        let _one = self.lock.lock();
        if let Ok(mut map) = self.read() {
            if map.remove(account).is_some() {
                if let Err(e) = self.write(&map) {
                    tracing::warn!("{e:#}");
                }
            }
        }
    }
}

impl<T: SecretStore> SecretStore for std::sync::Arc<T> {
    fn set(&self, account: &str, value: &str) -> anyhow::Result<()> {
        (**self).set(account, value)
    }
    fn get(&self, account: &str) -> anyhow::Result<Option<String>> {
        (**self).get(account)
    }
    fn delete(&self, account: &str) {
        (**self).delete(account)
    }
}

/// Every secret-bearing slot with its stable keychain account name.
fn slots(settings: &mut Settings) -> Vec<(String, &mut String)> {
    let mut out = Vec::new();
    for (i, s) in settings.mcp_servers.iter_mut().enumerate() {
        let id = if s.id.is_empty() {
            i.to_string()
        } else {
            s.id.clone()
        };
        for kv in s.env.iter_mut() {
            out.push((
                format!("{ACCOUNT_PREFIX}mcp/{id}/env/{}", kv.name),
                &mut kv.value,
            ));
        }
        for kv in s.headers.iter_mut() {
            out.push((
                format!("{ACCOUNT_PREFIX}mcp/{id}/header/{}", kv.name),
                &mut kv.value,
            ));
        }
    }
    for (i, a) in settings.custom_agents.iter_mut().enumerate() {
        let id = if a.id.is_empty() {
            i.to_string()
        } else {
            a.id.clone()
        };
        for kv in a.env.iter_mut() {
            out.push((
                format!("{ACCOUNT_PREFIX}agent/{id}/env/{}", kv.name),
                &mut kv.value,
            ));
        }
    }
    for (i, t) in settings.alert_targets.iter_mut().enumerate() {
        let id = if t.id.is_empty() {
            i.to_string()
        } else {
            t.id.clone()
        };
        out.push((format!("{ACCOUNT_PREFIX}alert/{id}/url"), &mut t.url));
    }
    out
}

/// Replaces references with the stored values. Returns true if any plaintext value
/// was found (it should be migrated).
pub(crate) fn resolve(settings: &mut Settings, vault: &Vault) -> bool {
    let mut plaintext = false;
    let mut slots = slots(settings);
    if slots.iter().all(|(_, v)| v.is_empty()) {
        return false; // nothing stored: don't touch the keychain
    }
    for (slot_key, value) in slots.iter_mut() {
        // Only a reference to the field's own key is one (a value typed as
        // `keychain:other` must not read another field's secret; it is plain text).
        if value.strip_prefix(REF_PREFIX) == Some(slot_key.as_str()) {
            match vault.get(slot_key.as_str()) {
                Ok(Some(v)) => **value = v,
                Ok(None) => {
                    tracing::warn!("a stored secret ({slot_key}) is missing from the keychain")
                }
                Err(e) => tracing::warn!(
                    "couldn't read the keychain for a stored secret ({slot_key}): {e:#}"
                ),
            }
        } else if !value.is_empty() {
            plaintext = true;
        }
    }
    plaintext
}

/// A copy of `settings` safe to write to the database: values moved to the keychain
/// item and replaced by references. Keys no longer used are dropped from the item.
pub(crate) fn externalize(settings: &Settings, vault: &Vault) -> Settings {
    let mut out = settings.clone();
    let mut slots = slots(&mut out);
    if slots.iter().all(|(_, v)| v.is_empty()) && vault.cache.lock().is_none() {
        return out; // no secrets, keychain never needed
    }
    let mut next = BTreeMap::new();
    // Set when a reference couldn't be resolved because the keychain failed: the
    // item is then left exactly as it is (rewriting it would lose those entries).
    let mut unreadable = false;
    for (key, value) in slots.iter() {
        if value.is_empty() {
            continue;
        }
        // Unresolved reference to this very slot (keychain was unavailable at load):
        // keep the stored value, never store the reference text as the secret.
        if value.strip_prefix(REF_PREFIX) == Some(key.as_str()) {
            match vault.get(key) {
                Ok(Some(v)) => {
                    next.insert(key.clone(), v);
                }
                Ok(None) => {}
                Err(e) => {
                    tracing::warn!("keychain unreadable, leaving stored secrets untouched: {e:#}");
                    unreadable = true;
                }
            }
            continue;
        }
        next.insert(key.clone(), (*value).clone());
    }
    if unreadable {
        return out;
    }
    match vault.replace(next) {
        Ok(()) => {
            for (key, value) in slots.iter_mut() {
                if !value.is_empty() && value.strip_prefix(REF_PREFIX) != Some(key.as_str()) {
                    **value = format!("{REF_PREFIX}{key}");
                }
            }
        }
        Err(e) => {
            tracing::warn!("keychain unavailable, keeping secrets in the database: {e:#}");
            // Plaintext fallback; unresolved refs stay refs.
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{KeyValue, McpServer};

    #[test]
    fn file_store_round_trips_privately() {
        let dir = std::env::temp_dir().join(format!("kv-secrets-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("secrets.json");
        let store = FileStore::new(path.clone());
        assert_eq!(store.get("a").unwrap(), None);
        store.set("a", "one").unwrap();
        store.set("b", "two").unwrap();
        store.set("a", "uno").unwrap();
        // A second store on the same file (a restart) sees the values.
        let again = FileStore::new(path.clone());
        assert_eq!(again.get("a").unwrap().as_deref(), Some("uno"));
        assert_eq!(again.get("b").unwrap().as_deref(), Some("two"));
        again.delete("b");
        assert_eq!(store.get("b").unwrap(), None);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&path).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600);
        }
        // No temp files left behind.
        let names: Vec<_> = std::fs::read_dir(&dir)
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        assert_eq!(names.len(), 1, "{names:?}");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn file_store_never_overwrites_an_unreadable_file() {
        let dir = std::env::temp_dir().join(format!("kv-secrets-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("secrets.json");
        std::fs::write(&path, "not json").unwrap();
        let store = FileStore::new(path.clone());
        assert!(store.get("a").is_err());
        assert!(store.set("a", "x").is_err());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "not json");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    fn settings() -> Settings {
        let mut s = Settings::default();
        s.mcp_servers.push(McpServer {
            id: "m1".into(),
            headers: vec![KeyValue {
                name: "Authorization".into(),
                value: "Bearer xyz".into(),
            }],
            env: vec![
                KeyValue {
                    name: "TOKEN".into(),
                    value: "abc".into(),
                },
                KeyValue {
                    name: "E".into(),
                    value: String::new(),
                },
            ],
            ..serde_json::from_str("{}").unwrap()
        });
        s
    }

    #[derive(Default)]
    struct Counting {
        inner: Memory,
        gets: std::sync::Arc<std::sync::atomic::AtomicUsize>,
        sets: std::sync::Arc<std::sync::atomic::AtomicUsize>,
    }

    impl SecretStore for Counting {
        fn set(&self, a: &str, v: &str) -> anyhow::Result<()> {
            self.sets.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            self.inner.set(a, v)
        }
        fn get(&self, a: &str) -> anyhow::Result<Option<String>> {
            self.gets.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            self.inner.get(a)
        }
        fn delete(&self, a: &str) {
            self.inner.delete(a)
        }
    }

    #[test]
    fn round_trip_and_cleanup() {
        let vault = Vault::new(Box::new(Memory::default()));
        let stored = externalize(&settings(), &vault);
        let json = serde_json::to_string(&stored).unwrap();
        assert!(!json.contains("abc") && !json.contains("xyz"), "{json}");
        let mut back = stored.clone();
        assert!(!resolve(&mut back, &vault));
        assert_eq!(back.mcp_servers[0].env[0].value, "abc");
        assert_eq!(back.mcp_servers[0].headers[0].value, "Bearer xyz");
        assert_eq!(vault.load().unwrap().len(), 2);
        // Removing the server drops its secrets from the item.
        externalize(&Settings::default(), &vault);
        assert!(vault.load().unwrap().is_empty());
    }

    #[test]
    fn alert_webhook_urls_live_in_the_keychain() {
        let vault = Vault::new(Box::new(Memory::default()));
        let mut s = Settings::default();
        s.alert_targets.push(crate::model::AlertTarget {
            id: "t1".into(),
            url: "https://hooks.slack.com/services/T0/B0/hunter2".into(),
            ..Default::default()
        });
        let stored = externalize(&s, &vault);
        let json = serde_json::to_string(&stored).unwrap();
        assert!(!json.contains("hunter2"), "{json}");
        assert_eq!(stored.alert_targets[0].url, "keychain:secret/alert/t1/url");
        let mut back = stored.clone();
        assert!(!resolve(&mut back, &vault));
        assert_eq!(back.alert_targets[0].url, s.alert_targets[0].url);
        // Removing the target drops its secret.
        externalize(&Settings::default(), &vault);
        assert!(vault.load().unwrap().is_empty());
    }

    #[test]
    fn plaintext_is_detected_for_migration() {
        let mut s = settings();
        assert!(resolve(&mut s, &Vault::new(Box::new(Memory::default()))));
    }

    #[test]
    fn keychain_is_read_once_and_written_only_on_change() {
        use std::sync::atomic::Ordering::SeqCst;
        let c = Counting::default();
        let (gets, sets) = (c.gets.clone(), c.sets.clone());
        let vault = Vault::new(Box::new(c));
        let stored = externalize(&settings(), &vault);
        assert_eq!(sets.load(SeqCst), 1);
        for _ in 0..3 {
            let mut s = stored.clone();
            resolve(&mut s, &vault);
            externalize(&s, &vault);
        }
        assert_eq!(gets.load(SeqCst), 1, "one read per process");
        assert_eq!(sets.load(SeqCst), 1, "unchanged secrets are not rewritten");
        let mut changed = stored.clone();
        resolve(&mut changed, &vault);
        changed.mcp_servers[0].env[0].value = "new".into();
        externalize(&changed, &vault);
        assert_eq!(sets.load(SeqCst), 2);
    }

    /// Fails reads while `fail` is set; counts writes.
    struct Flaky {
        inner: Memory,
        fail: std::sync::Arc<std::sync::atomic::AtomicBool>,
        writes: std::sync::Arc<std::sync::atomic::AtomicUsize>,
    }

    impl SecretStore for Flaky {
        fn set(&self, a: &str, v: &str) -> anyhow::Result<()> {
            self.writes
                .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            self.inner.set(a, v)
        }
        fn get(&self, a: &str) -> anyhow::Result<Option<String>> {
            if self.fail.load(std::sync::atomic::Ordering::SeqCst) {
                anyhow::bail!("locked");
            }
            self.inner.get(a)
        }
        fn delete(&self, a: &str) {
            self.writes
                .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            self.inner.delete(a)
        }
    }

    #[test]
    fn failed_read_is_not_cached_and_never_rewrites_the_vault() {
        use std::sync::atomic::Ordering::SeqCst;
        let fail = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let writes = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let mem = Memory::default();
        let seed = Vault::new(Box::new(Memory::default()));
        let stored = externalize(&settings(), &seed);
        mem.set(
            VAULT_ACCOUNT,
            &serde_json::to_string(&*seed.load().unwrap()).unwrap(),
        )
        .unwrap();
        let vault = Vault::new(Box::new(Flaky {
            inner: mem,
            fail: fail.clone(),
            writes: writes.clone(),
        }));
        fail.store(true, SeqCst);
        let mut s = stored.clone();
        resolve(&mut s, &vault);
        assert!(s.mcp_servers[0].env[0].value.starts_with(REF_PREFIX));
        // Saving while the keychain is unreadable leaves it alone.
        externalize(&s, &vault);
        assert_eq!(writes.load(SeqCst), 0);
        // The failure wasn't cached: once readable, references resolve.
        fail.store(false, SeqCst);
        let mut s = stored.clone();
        resolve(&mut s, &vault);
        assert_eq!(s.mcp_servers[0].env[0].value, "abc");
    }

    #[test]
    fn a_reference_to_another_field_is_not_resolved() {
        let vault = Vault::new(Box::new(Memory::default()));
        let mut stored = externalize(&settings(), &vault);
        let mut other = settings();
        other.mcp_servers[0].id = "m2".into();
        other.mcp_servers[0].env[0].value = "keychain:secret/mcp/m1/env/TOKEN".into();
        let _ = &mut stored;
        resolve(&mut other, &vault);
        assert_eq!(
            other.mcp_servers[0].env[0].value,
            "keychain:secret/mcp/m1/env/TOKEN"
        );
    }
}
